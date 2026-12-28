//! The wallet the GlobalServer owns: gold, coupons, diamond and the rewards an
//! account has claimed, kept in one file per server. The client only asks; the
//! price and the reward come from the server's cfg. [designed]

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use super::protocol::*;
use crate::config::{GameConfigs, LocalizationDb, PlayerProfileSave};
use crate::store_mgr::StoreMgr;
use crate::ui::reward_panel as rewards;

/// The most the depot pays for one item sold or dismantled; no cfg has it. An
/// item the lobby shop sells brings at most its cheapest price, see
/// [`WalletRules::sell_gold`]. [designed]
pub const SELL_GOLD: u32 = 120;
pub const DISMANTLE_COUPONS: u32 = 10;
/// The price of a bigger blueprint slot; no cfg has it. [designed]
pub const BLUEPRINT_EXPAND_GOLD: u64 = 200;
/// The talent reset price when `cfg.TalentResetCfg` is empty. [designed]
const TALENT_RESET_FALLBACK: u64 = 500;
/// Said when a claim was paid before.
pub const ALREADY_CLAIMED: &str = "Already claimed.";
/// How many answered requests are kept per account, to answer a repeat. [designed]
const ANSWERS_KEPT: usize = 32;
/// The days of the sign-in panel.
const SIGN_IN_DAYS: std::ops::RangeInclusive<i32> = 1..=7;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Balance {
    pub gold: u32,
    pub coupons: u32,
    pub diamond: u32,
}

impl Balance {
    pub fn of(profile: &PlayerProfileSave) -> Self {
        let clamp = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
        Self {
            gold: clamp(profile.gold),
            coupons: clamp(profile.coupons),
            diamond: clamp(profile.diamond),
        }
    }

    /// The `text` of a wallet request: the client's own balance.
    pub fn encode(self) -> String {
        format!("{},{},{}", self.gold, self.coupons, self.diamond)
    }

    pub fn decode(text: &str) -> Option<Self> {
        let mut parts = text.split(',').map(|p| p.parse::<u32>().ok());
        let balance = Self {
            gold: parts.next()??,
            coupons: parts.next()??,
            diamond: parts.next()??,
        };
        parts.next().is_none().then_some(balance)
    }

    /// Takes `cost` of `cfg.ShopCfg`'s money type: 1 gold, 2 diamond, 3 coupons.
    fn pay(&mut self, money_type: i32, cost: u64) -> Result<(), String> {
        let have = match money_type {
            1 => &mut self.gold,
            2 => &mut self.diamond,
            3 => &mut self.coupons,
            _ => return Err("This money type is not held here.".to_owned()),
        };
        match u32::try_from(cost) {
            Ok(cost) if *have >= cost => {
                *have -= cost;
                Ok(())
            }
            _ => Err(format!(
                "Insufficient {} (need {cost}).",
                StoreMgr::money_label(money_type)
            )),
        }
    }

    fn add(&mut self, other: Self) {
        self.gold = self.gold.saturating_add(other.gold);
        self.coupons = self.coupons.saturating_add(other.coupons);
        self.diamond = self.diamond.saturating_add(other.diamond);
    }
}

/// The `text` of a numbered request: the client's balance, then the number.
pub fn request_text(balance: Balance, seq: u64) -> String {
    format!("{};{seq}", balance.encode())
}

/// The balance and the number in a request's `text`.
fn split_request(text: &str) -> (&str, Option<u64>) {
    match text.split_once(';') {
        Some((balance, seq)) => (balance, seq.parse().ok()),
        None => (text, None),
    }
}

/// A reply's message with the number of the request it answers: the response
/// packet has no field for it.
pub fn numbered_reply(text: &str, message: String) -> String {
    match split_request(text).1 {
        Some(seq) => format!("#{seq}|{message}"),
        None => message,
    }
}

/// The number on a reply's message, and the message without it.
pub fn split_reply(message: &str) -> (Option<u64>, &str) {
    message
        .strip_prefix('#')
        .and_then(|rest| rest.split_once('|'))
        .and_then(|(seq, rest)| Some((Some(seq.parse().ok()?), rest)))
        .unwrap_or((None, message))
}

/// One thing the client asked for and has not been answered about.
#[derive(Debug, Clone, Default)]
pub struct WalletRequest {
    pub op: u8,
    pub target_id: i32,
    pub param: i32,
    /// The appearance a paid remodel gets once the server takes the money.
    pub appearance: Option<Box<PlayerProfileSave>>,
}

impl WalletRequest {
    pub fn new(op: u8, target_id: i32, param: i32) -> Self {
        Self { op, target_id, param, appearance: None }
    }

    /// Whether `other` asks for the same thing, so one answer is enough.
    pub(super) fn repeats(&self, other: &Self) -> bool {
        // Every GM balance is sent: the last one is the one that counts.
        if self.op == LOBBY_OP_GM_SET_WALLET {
            return false;
        }
        let takes_item = |op| matches!(op, LOBBY_OP_SELL | LOBBY_OP_DISMANTLE);
        self.target_id == other.target_id
            && (self.op == other.op || (takes_item(self.op) && takes_item(other.op)))
    }
}

/// The server's answer to one [`WalletRequest`].
#[derive(Message, Debug, Clone)]
pub struct WalletReply {
    pub request: WalletRequest,
    pub accepted: bool,
    pub balance: Balance,
    pub message: String,
}

impl WalletReply {
    /// Whether the client has to record and hand over what it asked for: the
    /// server did it now, or it holds a claim that the client has no record
    /// of. A role keeps that record and its items in one file, so without the
    /// record it never got them. The money is not paid again. [designed]
    pub fn hands_over(&self) -> bool {
        self.accepted || self.message == ALREADY_CLAIMED
    }
}

/// Whether `op` moves money, so that its answer carries a balance to take over.
pub fn is_wallet_op(op: u8) -> bool {
    matches!(
        op,
        LOBBY_OP_SHOP_BUY
            | LOBBY_OP_CLAIM_ACHIEVEMENT
            | LOBBY_OP_SYNC_WALLET..=LOBBY_OP_GM_SET_WALLET
    )
}

/// The prices and rewards, read from cfg once when the server starts.
#[derive(Debug, Default, Clone)]
pub struct WalletRules {
    /// shop id -> money type, unit price, buy limit.
    shop: HashMap<i32, (i32, u64, i32)>,
    /// item id -> its cheapest price here, and whether one of its offers takes gold.
    resale: HashMap<i32, (u64, bool)>,
    achievements: HashMap<i32, Balance>,
    sign_ins: HashMap<i32, Balance>,
    activities: HashMap<i32, Balance>,
    talent_reset: u64,
    remodel: u64,
}

impl WalletRules {
    pub fn from_configs(configs: &GameConfigs) -> Self {
        // Only the names need a language, and no name is kept.
        let l10n = LocalizationDb::default();
        let mut shop = HashMap::new();
        let mut resale: HashMap<i32, (u64, bool)> = HashMap::new();
        for s in &configs.shop_cfgs {
            let Some(offer) = StoreMgr::offer_price(s.shop_id, configs) else {
                continue;
            };
            shop.insert(s.shop_id, (offer.money_type, offer.unit_price, offer.limit));
            // An offer in a money the wallet does not hold cannot be bought.
            if matches!(offer.money_type, 1..=3) {
                let row = resale.entry(offer.item_id).or_insert((u64::MAX, false));
                row.0 = row.0.min(offer.unit_price);
                row.1 |= offer.money_type == 1;
            }
        }
        let achievements = configs
            .achievement_tasks
            .iter()
            .map(|a| {
                let grants = rewards::achievement_grants(configs, &l10n, a.id);
                (a.id, rewards::currency_of(&grants))
            })
            .collect();
        let sign_ins = SIGN_IN_DAYS
            .map(|day| {
                let grants = rewards::sign_in_grants(configs, &l10n, day as u32);
                (day, rewards::currency_of(&grants))
            })
            .collect();
        let activities = configs
            .activity_tasks
            .iter()
            .map(|a| {
                let grants = rewards::activity_grants(configs, &l10n, a.id);
                (a.id, rewards::currency_of(&grants))
            })
            .collect();
        Self {
            shop,
            resale,
            achievements,
            sign_ins,
            activities,
            talent_reset: configs
                .talent_reset_cfgs
                .first()
                .map_or(TALENT_RESET_FALLBACK, |c| c.cost_monty_num.max(0) as u64),
            remodel: configs.recreate_role_money(),
        }
    }

    /// Gold for selling one `item_id`. Never more than the number any offer of
    /// it asks, whatever the money, so buying and selling gains nothing. An item
    /// no offer sells can only have been given, and brings the flat value. [designed]
    fn sell_gold(&self, item_id: i32) -> u32 {
        self.resale
            .get(&item_id)
            .map_or(SELL_GOLD, |&(cheapest, _)| capped(SELL_GOLD, cheapest))
    }

    /// Coupons for dismantling one `item_id`, under the same cap. An item sold
    /// for gold brings none, or gold would turn into coupons. [designed]
    fn dismantle_coupons(&self, item_id: i32) -> u32 {
        match self.resale.get(&item_id) {
            None => DISMANTLE_COUPONS,
            Some((_, true)) => 0,
            Some(&(cheapest, false)) => capped(DISMANTLE_COUPONS, cheapest),
        }
    }
}

fn capped(value: u32, price: u64) -> u32 {
    u32::try_from(price).map_or(value, |price| value.min(price))
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Account {
    balance: Balance,
    claimed: BTreeSet<String>,
    /// The last numbered requests answered, oldest first.
    #[serde(default)]
    answers: Vec<Answer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Answer {
    seq: u64,
    op: u8,
    target_id: i32,
    param: i32,
    done: bool,
    message: String,
}

/// The accounts of one server.
#[derive(Debug, Default)]
pub struct WalletBook {
    rules: WalletRules,
    accounts: BTreeMap<String, Account>,
    /// Bought this run, per account and shop id; the limit's period is unknown.
    bought: HashMap<(String, i32), i32>,
    path: Option<PathBuf>,
    /// The file is there and cannot be read: it is kept and nothing is changed.
    unreadable: bool,
    /// Set on the player's own in-process server, where the GM panel may set a balance.
    pub allow_gm: bool,
}

impl WalletBook {
    pub fn new(rules: WalletRules, path: Option<PathBuf>) -> Self {
        let mut book = Self { rules, path, ..Self::default() };
        let Some(path) = &book.path else {
            return book;
        };
        match std::fs::read_to_string(path) {
            Ok(raw) => match serde_json::from_str(&raw) {
                Ok(accounts) => book.accounts = accounts,
                Err(error) => {
                    warn!("GS wallet file {}: {error}", path.display());
                    book.unreadable = true;
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                warn!("GS wallet file {}: {error}", path.display());
                book.unreadable = true;
            }
        }
        book
    }

    /// The file of the server `server_id`, next to the profile.
    pub fn default_path(server_id: u32) -> Option<PathBuf> {
        // Unit tests keep no file unless they name one.
        if cfg!(test) {
            return None;
        }
        let profile = PlayerProfileSave::resolve_save_path();
        Some(profile.parent()?.join(format!("gs_{server_id}_wallets.json")))
    }

    fn save(&self) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let json = serde_json::to_string(&self.accounts).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    /// Answers one wallet request: whether it was done, the balance after it,
    /// and what to tell the player. An account not stored yet starts with the
    /// balance the client sends in `text`, once. A refusal changes nothing. A
    /// number answered before is answered the same way and not applied again,
    /// with the balance of now.
    pub fn apply(
        &mut self,
        name: &str,
        op: u8,
        target_id: i32,
        param: i32,
        text: &str,
    ) -> (bool, Balance, String) {
        let (text, seq) = split_request(text);
        // Asking for the balance again does no harm, so it takes no place.
        let seq = seq.filter(|_| op != LOBBY_OP_SYNC_WALLET);
        if self.unreadable {
            return (false, Balance::decode(text).unwrap_or_default(), "The server cannot read its wallet file.".to_owned());
        }
        let stored = self.accounts.get(name);
        if let Some(account) = stored
            && let Some(old) = account.answers.iter().find(|a| {
                Some(a.seq) == seq && (a.op, a.target_id, a.param) == (op, target_id, param)
            })
        {
            return (old.done, account.balance, old.message.clone());
        }
        let Some(mut account) = stored
            .cloned()
            .or_else(|| Balance::decode(text).map(|balance| Account { balance, ..default() }))
        else {
            return (false, Balance::default(), "The server has no wallet for this account.".to_owned());
        };
        let before = account.balance;
        let adopted = stored.is_none();
        let result = self.change(name, &mut account, op, target_id, param, text);
        let done = result.is_ok();
        let (balance, message) = match result {
            Ok(message) => (account.balance, message),
            Err(message) => {
                // Nothing of a refused request stays, but a first contact does.
                account = stored.cloned().unwrap_or(Account { balance: before, ..default() });
                (before, message)
            }
        };
        if let Some(seq) = seq {
            let message = message.clone();
            account.answers.push(Answer { seq, op, target_id, param, done, message });
            let old = account.answers.len().saturating_sub(ANSWERS_KEPT);
            account.answers.drain(..old);
        }
        if done || adopted || seq.is_some() {
            let old = self.accounts.insert(name.to_owned(), account);
            if let Err(error) = self.save() {
                warn!("GS wallet save: {error}");
                match old {
                    Some(old) => self.accounts.insert(name.to_owned(), old),
                    None => self.accounts.remove(name),
                };
                return (false, before, "The server could not save the wallet.".to_owned());
            }
        }
        if done && op == LOBBY_OP_SHOP_BUY {
            *self.bought.entry((name.to_owned(), target_id)).or_insert(0) += param.clamp(1, 99);
        }
        (done, balance, message)
    }

    fn change(
        &self,
        name: &str,
        account: &mut Account,
        op: u8,
        target_id: i32,
        param: i32,
        text: &str,
    ) -> Result<String, String> {
        let claim = |account: &mut Account, kind: &str, reward: Option<&Balance>| {
            let reward = *reward.ok_or_else(|| "Unknown reward.".to_owned())?;
            if !account.claimed.insert(format!("{kind}:{target_id}")) {
                return Err(ALREADY_CLAIMED.to_owned());
            }
            account.balance.add(reward);
            Ok("Claimed.".to_owned())
        };
        match op {
            LOBBY_OP_SYNC_WALLET => Ok(String::new()),
            LOBBY_OP_SHOP_BUY => {
                let &(money_type, unit_price, limit) = self
                    .rules
                    .shop
                    .get(&target_id)
                    .ok_or_else(|| "Not a lobby shop offer.".to_owned())?;
                let qty = param.clamp(1, 99);
                let bought = self.bought.get(&(name.to_owned(), target_id)).copied().unwrap_or(0);
                if bought + qty > limit {
                    return Err(format!("Purchase limit reached ({limit} max)."));
                }
                account.balance.pay(money_type, unit_price.saturating_mul(qty as u64))?;
                Ok("Purchased.".to_owned())
            }
            LOBBY_OP_CLAIM_ACHIEVEMENT => {
                claim(account, "achievement", self.rules.achievements.get(&target_id))
            }
            LOBBY_OP_CLAIM_SIGNIN => claim(account, "signin", self.rules.sign_ins.get(&target_id)),
            LOBBY_OP_CLAIM_ACTIVITY => {
                claim(account, "activity", self.rules.activities.get(&target_id))
            }
            LOBBY_OP_CLAIM_MAIL => {
                let gold = crate::ported::mail_panel::stand_in_mail_gold(target_id)
                    .map(|gold| Balance { gold, ..default() });
                claim(account, "mail", gold.as_ref())
            }
            // The inventory is the client's, so the server cannot tell whether
            // the item is there; it only sets what one item (`param`) is worth.
            LOBBY_OP_SELL | LOBBY_OP_DISMANTLE => {
                let sell = op == LOBBY_OP_SELL;
                let value = match (param > 0, sell) {
                    (false, _) => 0,
                    (true, true) => self.rules.sell_gold(param),
                    (true, false) => self.rules.dismantle_coupons(param),
                };
                if value == 0 {
                    return Err("Nothing is paid for this item. It stays in your depot.".to_owned());
                }
                account.balance.add(if sell {
                    Balance { gold: value, ..default() }
                } else {
                    Balance { coupons: value, ..default() }
                });
                Ok(if sell {
                    format!("Sold item for +{value} Gold!")
                } else {
                    format!("Dismantled item for +{value} Coupons!")
                })
            }
            LOBBY_OP_RESET_TALENT => {
                let cost = self.rules.talent_reset;
                account
                    .balance
                    .pay(3, cost)
                    .or_else(|_| account.balance.pay(1, cost))
                    .map_err(|_| "Insufficient currency to reset talents.".to_owned())?;
                Ok("Talents reset.".to_owned())
            }
            LOBBY_OP_REMODEL_ROLE => {
                account.balance.pay(1, self.rules.remodel)?;
                Ok("Appearance remodeled.".to_owned())
            }
            LOBBY_OP_EXPAND_BLUEPRINT => {
                account.balance.pay(1, BLUEPRINT_EXPAND_GOLD)?;
                Ok("Blueprint expanded.".to_owned())
            }
            LOBBY_OP_GM_SET_WALLET if self.allow_gm => {
                account.balance =
                    Balance::decode(text).ok_or_else(|| "No balance given.".to_owned())?;
                Ok(String::new())
            }
            _ => Err("The server does not do this.".to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{load_item_configs_for_tests, load_small_configs_for_tests};

    fn file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("devx-wallet-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        dir.join("gs_1_wallets.json")
    }

    /// A shop offer paid in gold, with its cfg price.
    fn gold_offer(rules: &WalletRules) -> (i32, u32) {
        let (&id, &(_, price, _)) = rules
            .shop
            .iter()
            .filter(|(_, (money, _, _))| *money == 1)
            .min_by_key(|(id, _)| **id)
            .expect("a gold offer");
        (id, u32::try_from(price).unwrap())
    }

    const HAVE: &str = "1000000,380,50";

    #[test]
    fn a_forged_price_is_charged_the_cfg_price() {
        let rules = WalletRules::from_configs(&load_small_configs_for_tests());
        let (shop_id, price) = gold_offer(&rules);
        assert!(price > 0);
        let mut book = WalletBook::new(rules, None);
        // The request has no place for a price; what stood there is the count,
        // and a count of nothing still buys one at full price.
        let (done, after, _) = book.apply("A", LOBBY_OP_SHOP_BUY, shop_id, 0, HAVE);
        assert!(done);
        assert_eq!(after.gold, 1_000_000 - price);
        // A balance sent later is not believed.
        let (done, again, _) = book.apply("A", LOBBY_OP_SYNC_WALLET, 0, 0, "9999999,9,9");
        assert!(done);
        assert_eq!(again, after);
        let (done, same, message) = book.apply("B", LOBBY_OP_SHOP_BUY, shop_id, 1, "0,0,0");
        assert!(!done, "{message}");
        assert_eq!(same, Balance::default());
    }

    #[test]
    fn a_second_claim_is_refused_after_a_gs_restart() {
        let rules = WalletRules::from_configs(&load_small_configs_for_tests());
        // The cfg's achievements pay items only, so take an event task with
        // money too, to see that the money is paid once.
        let achievement = *rules.achievements.keys().min().expect("an achievement");
        let paying = *rules
            .activities
            .iter()
            .filter(|(_, reward)| **reward != Balance::default())
            .map(|(id, _)| id)
            .min()
            .expect("an event task that pays money");
        let path = file("claim");
        let mut book = WalletBook::new(rules.clone(), Some(path.clone()));
        assert!(book.apply("A", LOBBY_OP_CLAIM_ACHIEVEMENT, achievement, 0, HAVE).0);
        let (done, paid, _) = book.apply("A", LOBBY_OP_CLAIM_ACTIVITY, paying, 0, HAVE);
        assert!(done);
        assert_ne!(paid, Balance::decode(HAVE).unwrap());
        drop(book);
        let mut book = WalletBook::new(rules, Some(path.clone()));
        for (op, id) in [
            (LOBBY_OP_CLAIM_ACHIEVEMENT, achievement),
            (LOBBY_OP_CLAIM_ACTIVITY, paying),
        ] {
            let (done, after, message) = book.apply("A", op, id, 0, HAVE);
            assert!(!done);
            assert_eq!(after, paid);
            assert_eq!(message, "Already claimed.");
        }
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn the_wallet_survives_a_gs_restart() {
        let rules = WalletRules::from_configs(&load_small_configs_for_tests());
        let (shop_id, price) = gold_offer(&rules);
        let path = file("restart");
        let mut book = WalletBook::new(rules.clone(), Some(path.clone()));
        assert!(book.apply("A", LOBBY_OP_SHOP_BUY, shop_id, 1, HAVE).0);
        drop(book);
        let mut book = WalletBook::new(rules.clone(), Some(path.clone()));
        let (_, after, _) = book.apply("A", LOBBY_OP_SYNC_WALLET, 0, 0, HAVE);
        assert_eq!(after.gold, 1_000_000 - price);

        // A file that cannot be read is kept, and nothing is done.
        std::fs::write(&path, "{ not json").unwrap();
        let mut book = WalletBook::new(rules, Some(path.clone()));
        assert!(!book.apply("A", LOBBY_OP_SELL, 1, 0, HAVE).0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    /// Buy, restart, the balance is the same, over the real socket.
    #[test]
    fn a_purchase_over_udp_is_the_same_balance_after_a_restart() {
        use crate::net::gs::{Client2Gs, GlobalServerHandle};

        let configs = load_small_configs_for_tests();
        let (shop_id, price) = gold_offer(&WalletRules::from_configs(&configs));
        let path = file("udp");
        let start = || {
            let mut server =
                GlobalServerHandle::bind("127.0.0.1:0", 1, "GS".to_owned(), &configs, 7777)
                    .expect("bind");
            server.book = WalletBook::new(WalletRules::from_configs(&configs), Some(path.clone()));
            let mut client = Client2Gs::default();
            let account = PlayerProfileSave::default().account_name;
            client
                .connect_direct_addr(server.local_addr, 1, "GS".to_owned(), "3.14.0.0", &account, 0)
                .expect("connect");
            (server, client)
        };
        let exchange = |server: &mut GlobalServerHandle,
                        client: &mut Client2Gs,
                        done: &dyn Fn(&Client2Gs) -> bool| {
            for _ in 0..500 {
                server.poll_and_step();
                client.poll_receive();
                if done(client) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            panic!("no answer");
        };
        let ask = |server: &mut GlobalServerHandle,
                   client: &mut Client2Gs,
                   profile: &PlayerProfileSave,
                   request: WalletRequest| {
            exchange(server, client, &|c| c.connected);
            assert!(client.request_wallet(profile, request));
            exchange(server, client, &|c| !c.wallet_replies.is_empty());
            client.wallet_replies.remove(0)
        };

        let profile = PlayerProfileSave { gold: 1_000_000, ..default() };
        let (mut server, mut client) = start();
        let buy = WalletRequest::new(LOBBY_OP_SHOP_BUY, shop_id, 1);
        let bought = ask(&mut server, &mut client, &profile, buy);
        assert!(bought.accepted, "{}", bought.message);
        assert_eq!(bought.balance.gold, 1_000_000 - price);
        drop((server, client));

        // A client that kept an old balance is given the server's.
        let (mut server, mut client) = start();
        let sync = WalletRequest::new(LOBBY_OP_SYNC_WALLET, 0, 0);
        let synced = ask(&mut server, &mut client, &profile, sync);
        assert_eq!(synced.balance, bought.balance);
        assert!(client.wallet_synced);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn no_offer_sells_or_dismantles_for_more_than_it_costs() {
        let rules = WalletRules::from_configs(&load_item_configs_for_tests());
        let item_of: HashMap<i32, i32> = load_item_configs_for_tests()
            .shop_cfgs
            .iter()
            .map(|s| (s.shop_id, s.shop_to_item_id))
            .collect();
        let start = Balance { gold: 1_000_000, coupons: 1_000_000, diamond: 1_000_000 };
        let sum = |b: Balance| u64::from(b.gold) + u64::from(b.coupons) + u64::from(b.diamond);
        let mut book = WalletBook::new(rules.clone(), None);
        let mut tried = 0;
        for (&shop_id, &(money_type, price, _)) in &rules.shop {
            if !matches!(money_type, 1..=3) {
                continue;
            }
            for op in [LOBBY_OP_SELL, LOBBY_OP_DISMANTLE] {
                let name = format!("{shop_id}-{op}");
                let (done, bought, message) =
                    book.apply(&name, LOBBY_OP_SHOP_BUY, shop_id, 1, &start.encode());
                assert!(done, "offer {shop_id}: {message}");
                let (_, after, _) = book.apply(&name, op, 1, item_of[&shop_id], "");
                // No money is created, and gold never becomes coupons.
                assert!(sum(after) - sum(bought) <= price, "offer {shop_id} op {op}");
                if money_type == 1 {
                    assert_eq!(after.coupons, bought.coupons, "offer {shop_id} op {op}");
                }
                assert!(sum(after) <= sum(start), "offer {shop_id} op {op}");
                tried += 1;
            }
        }
        assert!(tried > 1000, "{tried}");
        // An item only ever given keeps the flat values; no item brings nothing.
        assert_eq!(book.apply("new", LOBBY_OP_SELL, 1, 999_999_999, "0,0,0").1.gold, SELL_GOLD);
        assert!(!book.apply("new", LOBBY_OP_SELL, 1, 0, "0,0,0").0);
    }

    #[test]
    fn a_repeated_number_is_answered_and_not_applied_again() {
        let rules = WalletRules::from_configs(&load_small_configs_for_tests());
        let (shop_id, price) = gold_offer(&rules);
        let have = Balance::decode(HAVE).unwrap();
        let path = file("repeat");
        let mut book = WalletBook::new(rules.clone(), Some(path.clone()));
        let first = book.apply("A", LOBBY_OP_SHOP_BUY, shop_id, 1, &request_text(have, 7));
        assert!(first.0, "{}", first.2);
        let poor = request_text(Balance::default(), 8);
        let refused = book.apply("B", LOBBY_OP_SHOP_BUY, shop_id, 1, &poor);
        assert!(!refused.0);
        drop(book);
        // The answers are in the file, so a restart changes nothing.
        let mut book = WalletBook::new(rules, Some(path.clone()));
        assert_eq!(book.apply("A", LOBBY_OP_SHOP_BUY, shop_id, 1, &request_text(have, 7)), first);
        assert_eq!(book.apply("B", LOBBY_OP_SHOP_BUY, shop_id, 1, &poor), refused);
        // A new number is a new purchase.
        let (_, after, _) = book.apply("A", LOBBY_OP_SELL, 1, 999_999_999, &request_text(have, 9));
        assert_eq!(after.gold, have.gold - price + SELL_GOLD);
        // A repeat shows the balance of now, not the one of then.
        let (_, repeat, _) = book.apply("A", LOBBY_OP_SHOP_BUY, shop_id, 1, &request_text(have, 7));
        assert_eq!(repeat, after);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn only_the_own_server_takes_a_gm_balance() {
        let mut book = WalletBook::new(WalletRules::default(), None);
        assert!(book.apply("A", LOBBY_OP_SYNC_WALLET, 0, 0, "1,2,3").0);
        assert!(!book.apply("A", LOBBY_OP_GM_SET_WALLET, 0, 0, "9,9,9").0);
        book.allow_gm = true;
        let (done, after, _) = book.apply("A", LOBBY_OP_GM_SET_WALLET, 0, 0, "9,9,9");
        assert!(done);
        assert_eq!(after, Balance { gold: 9, coupons: 9, diamond: 9 });
    }
}
