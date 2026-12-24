---
name: port-feature
description: Port one panel of the original game into bevy_zero_game with devx_cli port. Use when asked to port, implement, fix or verify a feature of the ledger in port/features/.
---

# Port one feature

Work on exactly one ledger feature. Run every command from the repository root.

    C=devx_unity_rust/target/release/devx_cli
    A=test/lite4.0.apk
    G=bevy_zero_game

If the binary is missing or older than its sources:

    cargo build --release --manifest-path devx_unity_rust/Cargo.toml --bin devx_cli

## Steps

1. The id you were given, or the one that "$C port next" prints.
2. "$C port install ID $A --game $G --dry-run", read what would change, then run it without --dry-run. If it says bound nodes would be removed, stop and report that. Passing --accept-removed is the user's decision.
3. "$C port brief ID $A --game $G" prints the path of one document with the slots, listeners, calls, strings, unknowns and pseudo-C. Read all of it.
4. "$C port scaffold ID $A --game $G". It rewrites the _gen.rs file and leaves your module alone.
5. For each cfg table the methods read: "$C port cfg TableName $A --game $G". If the decoded file is missing, run decode-oc for that table first.
6. Port the methods into bevy_zero_game/src/ported/MODULE.rs. Do not edit _gen.rs files, ported/mod.rs or anything under ported/cfg/: they are regenerated.
7. In port/features/ID.json set each method's status: "ported", or "not_applicable" with a note saying why. A method you could not work out stays "todo", with a note.
8. Make the panel reachable: the screen that opens it in the original sends OpenPorted("ID"). "grep -l ID port/features/*.json" shows which classes open it. Replace any stand-in the game has for this panel, and check nothing else still uses it.
9. Add tests to the module for each behaviour you ported. Extend port/scenarios/ID.json to click and assert what a player would see.
10. "$C port verify ID --game $G" and fix until "ok" is true.
11. Open the screenshots under port/.verify/ID/ and say what you see, including what looks wrong.

## Rules

- Trust order: ARM64 disassembly, then serialized data and cfg tables, then pseudo-C checked against the disassembly, then the MockServer, then plain pseudo-C. Short methods in the pseudo-C are sometimes wrong with no warning, so check the ones a rule depends on:

        $C disasm-il2cpp $A --type SC.UI.ClassName --method MethodName --disasm

- Tag every ported rule with its source in a comment, such as [ARM64 0x18D871C] or [cfg.GunCfg].
- Write "unknown" instead of guessing. A rule you had to design yourself is marked [DESIGNED].
- Do not copy pseudo-C or disassembly into any tracked file. Names, addresses and hashes only.
- The game depends on Bevy 0.20.1, std and serde only. Use the bevy-* skills for the API.
- The original has no server here. Where a method sends a request, keep the client behaviour and record what the server would have to do.
- Never run "port accept": only the user judges the screenshots. A feature that only needs review is finished work, to be reported as waiting.
- "port done" succeeds only once every method is settled and every check passed, including an accepted screenshot.
- One heavy job at a time, CARGO_BUILD_JOBS=2, TMPDIR on the main disk. Stop if less than 25 GB is free.
- Do not commit unless the caller asked you to.
