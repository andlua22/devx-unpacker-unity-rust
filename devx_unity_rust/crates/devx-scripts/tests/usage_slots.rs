//! The names that the usage table of the lite4 build gives back, checked against
//! the build itself. Skipped when the APK is not there.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;

use il2cpp_dumper::config::Config;
use il2cpp_dumper::il2cpp::base::Il2Cpp;
use il2cpp_dumper::recovery::usage_table::{self, Slot};
use il2cpp_dumper::session::LoadedIl2CppSession;

const TYPE_INFO: u8 = 1;
const METHOD_REF: u8 = 6;

fn lite4() -> Option<LoadedIl2CppSession> {
    let apk = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../test/lite4.0.apk");
    let mut zip = zip::ZipArchive::new(File::open(apk).ok()?).expect("the APK is a zip");
    let mut read = |name: &str| {
        let mut bytes = Vec::new();
        zip.by_name(name)
            .expect(name)
            .read_to_end(&mut bytes)
            .expect(name);
        bytes
    };
    let binary = read("lib/arm64-v8a/libil2cpp.so");
    let metadata = read("assets/bin/Data/Managed/Metadata/global-metadata.dat");
    Some(
        LoadedIl2CppSession::open_from_bytes(binary, metadata, None, Config::default())
            .expect("the build parses"),
    )
}

/// The tokens the image still holds, as the dumper finds them.
fn tokens(il2cpp: &Il2Cpp) -> Vec<(u64, u8, u32)> {
    let mut found = Vec::new();
    for section in &il2cpp.data_sections {
        let end = section.offset_end.min(il2cpp.stream.len());
        for offset in (section.offset..end.saturating_sub(8)).step_by(8) {
            let Ok(value) = il2cpp.stream.peek_u64_at(offset) else {
                continue;
            };
            let kind = (value >> 29) as u8;
            let index = ((value & 0x1FFF_FFFE) >> 1) as u32;
            if value > u64::from(u32::MAX) || !(1..=6).contains(&kind) || value & 1 == 0 {
                continue;
            }
            found.push((il2cpp.get_rva(il2cpp.map_rtva(offset)), kind, index));
        }
    }
    found
}

fn random(state: &mut u64, below: usize) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state % below as u64) as usize
}

/// Hides tokens in runs as long as the ones the image lacks, and returns for
/// each kind how many hidden slots the neighbours named and how many rightly.
fn hide_known(slots: &[Slot]) -> HashMap<u8, (u32, u32)> {
    let lengths: Vec<usize> = slots
        .split(|slot| matches!(slot, Slot::Token { .. }))
        .map(<[Slot]>::len)
        .filter(|&length| length > 0)
        .collect();
    let mut score: HashMap<u8, (u32, u32)> = HashMap::new();
    let mut state = 0x9E37_79B9_7F4A_7C15;
    for _ in 0..100 {
        let mut tried = slots.to_vec();
        let mut hidden = Vec::new();
        for &length in &lengths {
            for _ in 0..200 {
                let from = 1 + random(&mut state, slots.len() - length - 2);
                let around = &tried[from - 1..=from + length];
                if around.iter().all(|s| matches!(s, Slot::Token { .. })) {
                    tried[from..from + length].fill(Slot::Word(1 << 40));
                    hidden.extend(from..from + length);
                    break;
                }
            }
        }
        let named: HashMap<usize, (u8, u32)> = usage_table::infer_gaps(&tried, &[])
            .into_iter()
            .map(|(at, kind, index)| (at, (kind, index)))
            .collect();
        for at in hidden {
            if let Some(&(kind, index)) = named.get(&at) {
                let entry = score.entry(kind).or_default();
                entry.0 += 1;
                entry.1 += u32::from(slots[at] == Slot::Token { kind, index });
            }
        }
    }
    score
}

#[test]
fn inferred_slot_names_hold_up_against_the_lite4_build() {
    let Some(mut session) = lite4() else {
        eprintln!("skipped: test/lite4.0.apk is not there");
        return;
    };
    let LoadedIl2CppSession {
        metadata,
        il2cpp,
        executor,
        ..
    } = &mut session;
    let tokens = tokens(il2cpp);
    let (_, slots) = usage_table::table_slots(il2cpp, &tokens).expect("the build has a table");

    // What the neighbours name on their own, against the classes the runtime
    // recorded in the same slots.
    let classes = usage_table::class_types(il2cpp);
    let mut name = |index: u32| {
        let ty = il2cpp.types[index as usize].clone();
        executor.get_type_name(&ty, metadata, il2cpp, true, false)
    };
    let (mut both, mut conflicts) = (0, 0);
    for (at, kind, index) in usage_table::infer_gaps(&slots, &[]) {
        let Slot::Word(value) = slots[at] else {
            panic!("a token slot was renamed");
        };
        if let Some(&known) = classes.get(&value) {
            both += 1;
            conflicts += u32::from(kind != TYPE_INFO || name(index) != name(known));
        }
    }
    assert_eq!(both, 256);
    assert_eq!(conflicts, 0);

    // Measured on this build: 99.96% of MethodRef and 99.3% of TypeInfo.
    let score = hide_known(&slots);
    for (kind, floor) in [(METHOD_REF, 0.999), (TYPE_INFO, 0.99)] {
        let (named, right) = score.get(&kind).copied().unwrap_or_default();
        let precision = f64::from(right) / f64::from(named);
        eprintln!("kind {kind}: {right} of {named} right ({precision:.5})");
        assert!(named > 100, "kind {kind}: only {named} slots named");
        assert!(precision >= floor, "kind {kind}: precision {precision:.5}");
    }

    let live = usage_table::name_live_slots(il2cpp, metadata, &tokens);
    let count = |kind| live.inferred.iter().filter(|s| s.1 == kind).count();
    eprintln!(
        "{both} slots with both answers; inferred MethodRef {} TypeInfo {}",
        count(METHOD_REF),
        count(TYPE_INFO)
    );
    // More would mean that a slot another rule named anchored a run.
    assert_eq!(
        (count(METHOD_REF), count(TYPE_INFO), live.inferred.len()),
        (1225, 46, 1271)
    );
}
