//! Per-thread record of what an export wrote and what it dropped.
//!
//! Code that discards something calls [`record`], or [`hint`] when another path may still
//! write the object. Code that writes an object calls [`written`]. All of it does nothing
//! unless a [`LossScope`] is open on the same thread, so loading and the other exporters are
//! unaffected.

use devx_unity_schema::Loss;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    marker::PhantomData,
};

/// Object identities: source file, then path ids.
pub type ObjectSet = BTreeMap<String, BTreeSet<i64>>;

/// Ranks for [`hint`], most specific first: what the object's own renderer says.
pub const HINT_RENDERER: u8 = 1;
/// How the object was tried or is used otherwise, such as a clip that binds to nothing.
pub const HINT_USE: u8 = 2;
/// Why the object was not picked.
pub const HINT_PICK: u8 = 3;
/// It was picked, but nothing took it.
pub const HINT_UNTAKEN: u8 = 4;
/// Why the whole group that holds it was left out.
pub const HINT_GROUP: u8 = 5;

/// Everything collected by one [`LossScope`].
#[derive(Debug, Default)]
pub struct Record {
    pub losses: BTreeSet<Loss>,
    /// Objects written, by the output file they went into.
    pub written: BTreeMap<String, ObjectSet>,
    /// Objects that were parsed.
    pub read: ObjectSet,
    /// Objects whose serialized fields are in an output file, whether or not all of them is.
    pub held: ObjectSet,
    /// Why an object may have been left out: the reason of the lowest rank seen.
    pub hints: BTreeMap<String, BTreeMap<i64, (u8, String)>>,
}

thread_local! {
    static ACTIVE: RefCell<Option<Record>> = const { RefCell::new(None) };
}

/// Collects what happens on this thread until it is finished or dropped.
pub struct LossScope {
    outer: Option<Record>,
    // The records live in thread-local storage.
    not_send: PhantomData<*const ()>,
}

impl LossScope {
    pub fn start() -> Self {
        Self {
            outer: ACTIVE.with(|active| active.replace(Some(Record::default()))),
            not_send: PhantomData,
        }
    }

    pub fn finish(self) -> Record {
        ACTIVE
            .with(|active| active.borrow_mut().take())
            .unwrap_or_default()
    }
}

impl Drop for LossScope {
    fn drop(&mut self) {
        ACTIVE.with(|active| *active.borrow_mut() = self.outer.take());
    }
}

/// True while a [`LossScope`] is open on this thread.
pub fn active() -> bool {
    ACTIVE.with(|active| active.borrow().is_some())
}

fn with_record(apply: impl FnOnce(&mut Record)) {
    ACTIVE.with(|active| {
        if let Some(record) = active.borrow_mut().as_mut() {
            apply(record);
        }
    });
}

fn insert(set: &mut ObjectSet, source_file: &str, path_id: i64) {
    match set.get_mut(source_file) {
        Some(ids) => {
            ids.insert(path_id);
        }
        None => {
            set.insert(source_file.to_owned(), BTreeSet::from([path_id]));
        }
    }
}

pub fn push(loss: Loss) {
    with_record(|record| {
        record.losses.insert(loss);
    });
}

pub fn record(
    source_file: &str,
    path_id: i64,
    class: &str,
    stage: &str,
    reason: impl Into<String>,
) {
    if active() {
        push(Loss {
            source_file: source_file.to_owned(),
            path_id,
            class: class.to_owned(),
            stage: stage.to_owned(),
            reason: reason.into(),
        });
    }
}

/// The object is in the output file `output`.
pub fn written(output: &str, source_file: &str, path_id: i64) {
    with_record(|record| {
        let set = record.written.entry(output.to_owned()).or_default();
        insert(set, source_file, path_id);
    });
}

/// The serialized fields of the object are in an output file, so that what is recorded about it
/// says what that file lacks.
pub fn held(source_file: &str, path_id: i64) {
    with_record(|record| insert(&mut record.held, source_file, path_id));
}

/// The object was parsed, so what this run says about it replaces what an earlier run said.
pub fn read(source_file: &str, path_id: i64) {
    with_record(|record| insert(&mut record.read, source_file, path_id));
}

/// Why the object is missing from the output if nothing writes or records it. The lowest
/// `rank` wins, then the first call.
pub fn hint(source_file: &str, path_id: i64, rank: u8, reason: &str) {
    with_record(|record| {
        let file = record.hints.entry(source_file.to_owned()).or_default();
        if file.get(&path_id).is_none_or(|(old, _)| rank < *old) {
            file.insert(path_id, (rank, reason.to_owned()));
        }
    });
}
