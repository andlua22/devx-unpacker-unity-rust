//! Drop statements that no path can reach.
//!
//! A list is a straight-line sequence, so anything after an unconditional
//! transfer at the same level is dead -- unless a later statement carries a
//! LABEL, because a branch from elsewhere can enter there. The rule is
//! therefore: after \`return\`/\`throw\`/\`goto\`/\`break\`/\`continue\`, delete the
//! statements up to (not including) the next \`Label\`, then keep scanning. After a
//! throw, a statement that holds a label some jump needs stays too, however
//! deep the label sits.
//!
//! ## Why these survive to the end of the pipeline
//!
//! Every structuring pass emits "the block, then its terminator" and several
//! of them splice a shared epilogue behind an early exit. When the last branch
//! to an epilogue is folded away the epilogue itself is deleted, but the
//! statements that followed the \`return\` inside the same block are not
//! anybody's business -- nothing downstream rewrites them, so they render:
//!
//! \`\`\`text
//! return *(nint*)((nint)&stack_66 +16);
//! goto L6;                 // target never emitted
//! obj2 = 0;                // dead
//! \`\`\`
//!
//! Deleting them is pure: an unreachable statement has no effect on the
//! emitted program, and the pass never touches a statement that follows a
//! label.
//!
//! ## What it refuses
//!
//! Only statements in the SAME list. A terminator nested in an \`if\` does not
//! make its siblings dead, so the walk descends into every nested list and
//! applies the rule there, independently.

use super::super::csharp::Stmt;
use super::{children, children_mut};
use super::il2cpp_cleanup::{
    collect_goto_targets, defines_referenced_label, drop_misplaced_raises,
};
use std::collections::HashSet;

fn is_terminator(s: &Stmt) -> bool {
    matches!(
        s,
        Stmt::Return(_) | Stmt::Throw(_) | Stmt::Goto(_) | Stmt::Break | Stmt::Continue | Stmt::YieldBreak
    )
}

fn drop_in_list(list: &mut Vec<Stmt>, targets: &HashSet<String>) -> usize {
    let mut removed = 0;
    let mut i = 0;
    while i < list.len() {
        if is_terminator(&list[i]) {
            // A raise printed as `throw` ends a list where the walk had left
            // it open, with code behind it that a jump still enters.
            let after_throw = matches!(list[i], Stmt::Throw(_));
            let mut j = i + 1;
            while j < list.len()
                && !matches!(list[j], Stmt::Label(_))
                && !(after_throw && defines_referenced_label(&list[j], targets))
            {
                j += 1;
            }
            if j > i + 1 {
                removed += j - i - 1;
                list.drain(i + 1..j);
            }
            i += 1;
        } else {
            i += 1;
        }
    }
    removed
}

fn walk(list: &mut Vec<Stmt>, targets: &HashSet<String>) -> usize {
    let mut n = 0;
    for s in list.iter_mut() {
        for k in children_mut(s) {
            n += walk(k, targets);
        }
    }
    n + drop_in_list(list, targets)
}

fn collect_labels(stmts: &[Stmt], out: &mut HashSet<String>) {
    for s in stmts {
        if let Stmt::Label(l) = s {
            out.insert(l.clone());
        }
        let mut kids = Vec::new();
        children(s, &mut kids);
        for k in kids {
            collect_labels(k, out);
        }
    }
}

/// One sweep, keeping what holds a label in `targets`.
fn sweep(stmts: &mut Vec<Stmt>, targets: &HashSet<String>) -> usize {
    // The coverage-repair tail is appended to the method body AFTER its last
    // terminator on purpose: it holds blocks the structured walk could not
    // place, including the function's out-of-line cold region (exception
    // landing pads entered by the unwinder, not by a `goto`). Those statements
    // are unreachable over recovered edges but they are the method's code, and
    // they carry no label when nothing jumps to them -- so this sweep deleted
    // them and the cold region vanished from the text
    // (`a_trailing_region_is_emitted_only_when_an_edge_proves_ownership`).
    // `idioms::prune_dead_code` already splits the list at the repair marker
    // for exactly this reason; do the same here.
    let repair_start = stmts
        .iter()
        .position(|s| matches!(s, Stmt::Comment(c) if c.starts_with("[recovery] emitted ")));
    match repair_start {
        Some(at) => {
            let mut tail = stmts.split_off(at);
            let n = walk(stmts, targets);
            stmts.append(&mut tail);
            n
        }
        None => walk(stmts, targets),
    }
}

pub fn apply(stmts: &mut Vec<Stmt>) -> usize {
    let raises = drop_misplaced_raises(stmts);
    // A dead region is kept only for a jump that stays and finds its label
    // nowhere else: a dead copy of a tail holds jumps to its own labels, and
    // copies of labels that live code defines too. So the targets start empty
    // and grow with what each sweep leaves dangling, until nothing new does.
    let mut targets = HashSet::new();
    let n = loop {
        let mut swept = stmts.clone();
        let n = sweep(&mut swept, &targets);
        let mut live = HashSet::new();
        collect_goto_targets(&swept, &mut live);
        let mut defined = HashSet::new();
        collect_labels(&swept, &mut defined);
        live.retain(|l| !defined.contains(l));
        if n == 0 || live.is_subset(&targets) {
            *stmts = swept;
            break n;
        }
        targets.extend(live);
    };
    if n > 0 && std::env::var("ILR_DEADTAIL").is_ok() {
        eprintln!("[deadtail] dropped {n}");
    }
    n + raises
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recovery::csharp::Expr;

    fn var(n: &str) -> Expr {
        Expr::Var(n.to_string())
    }

    #[test]
    fn statements_after_return_are_dropped() {
        let mut s = vec![
            Stmt::Return(Some(var("x"))),
            Stmt::Assign("dead".into(), None, Expr::Int(0)),
            Stmt::Eval(var("y")),
        ];
        assert_eq!(apply(&mut s), 2);
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn a_label_reopens_reachability() {
        let mut s = vec![
            Stmt::Return(Some(var("x"))),
            Stmt::Assign("dead".into(), None, Expr::Int(0)),
            Stmt::Label("L1".into()),
            Stmt::Return(Some(var("y"))),
        ];
        assert_eq!(apply(&mut s), 1);
        assert_eq!(s.len(), 3);
        assert!(matches!(s[1], Stmt::Label(_)));
    }

    /// Jumps inside dead code keep nothing: two copies of a tail that jump to
    /// each other both go.
    #[test]
    fn dead_copies_that_jump_to_each_other_go() {
        let copy = |label: &str, other: &str| Stmt::If {
            cond: var("c"),
            then_body: vec![Stmt::Label(label.into()), Stmt::Goto(other.into())],
            else_body: vec![],
        };
        let mut s = vec![Stmt::Return(None), copy("L1", "L2"), copy("L2", "L1")];
        assert_eq!(apply(&mut s), 2);
        assert_eq!(s.len(), 1);
    }

    /// Jumps inside dead code keep nothing: two dead blocks that jump to each
    /// other both go.
    #[test]
    fn dead_blocks_that_jump_to_each_other_go() {
        let block = |label: &str, other: &str| Stmt::If {
            cond: var("c"),
            then_body: vec![Stmt::Label(label.into()), Stmt::Goto(other.into())],
            else_body: vec![],
        };
        let mut s = vec![Stmt::Throw(var("e")), block("L1", "L2"), block("L2", "L1")];
        assert_eq!(apply(&mut s), 2);
        assert_eq!(s.len(), 1);
    }

    /// A block a jump enters stays behind a throw, wherever its label sits.
    #[test]
    fn a_statement_that_holds_a_jump_target_is_kept() {
        let mut s = vec![
            Stmt::If {
                cond: var("c"),
                then_body: vec![Stmt::Goto("L1".into())],
                else_body: vec![],
            },
            Stmt::Throw(var("e")),
            Stmt::Eval(var("dead")),
            Stmt::If {
                cond: var("d"),
                then_body: vec![Stmt::Label("L1".into()), Stmt::Eval(var("live"))],
                else_body: vec![],
            },
        ];
        assert_eq!(apply(&mut s), 1);
        assert_eq!(s.len(), 3);
    }

    #[test]
    fn nested_terminators_only_clear_their_own_list() {
        let mut s = vec![Stmt::If {
            cond: var("c"),
            then_body: vec![
                Stmt::Return(Some(Expr::Int(1))),
                Stmt::Assign("dead".into(), None, Expr::Int(0)),
            ],
            else_body: vec![],
        }];
        assert_eq!(apply(&mut s), 1);
        assert_eq!(s.len(), 1);
    }
}
