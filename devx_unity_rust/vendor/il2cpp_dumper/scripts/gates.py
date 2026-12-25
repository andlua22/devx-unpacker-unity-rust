#!/usr/bin/env python3
"""Before/after gates over the DiffableCs tree of a pseudo-C dump.

The counters read the text that `devx_cli dump-il2cpp --disasm --pseudo-c` wrote,
so that a change to recovery can be measured on a real binary. They are text
heuristics: a gate, not a proof. Zero does not mean the defect is gone.

usage: gates.py <dir with .cs files> [--table out.tsv]
       gates.py --selftest
"""

import argparse
import collections
import io
import os
import re
import sys

# Occurrences and methods, over the body without the InjectFix wrapper lines.
PATTERNS = {
    "goto": r"\bgoto\b",
    "list_add_remnant(_version)": r"\b_version\b",
    "IL2CPP_RaiseException": r"IL2CPP_RaiseException",
    "eh_runtime(__cxa/_Unwind)": r"__cxa_|_Unwind_",
    "IL2CPP_Box": r"IL2CPP_Box\(",
    "IL2CPP_InitMetadata": r"IL2CPP_InitMetadata",
    "IL2CPP_ClassInit": r"IL2CPP_ClassInit",
    "raw_call(fn_/fnptr)": r"\b(fn|fnptr)_(0x)?[0-9a-f]{4,}",
    "__abi": r"__abi",
    "static_fields +184": r"static_fields \+184",
    "+184 ))": r"\+184\)\)",
    "pseudo_arg in_xN/in_v": r"\bin_[xv][sdq]?\d+\b",
    "raw_pointer void*.ptr_": r"ptr_0x[0-9a-f]+",
    "flag +306/+224 guard": r"\+(306|224)\) ?[&=!]",
    "ternary with result": r"(\? result\d* :|: result\d*[;)])",
    "return result": r"\breturn result\d*;",
    "default-local M x = default": r"\bM \w+ = default;",
    "array nint deref": r"\*\(nint\*\)\(",
}
PATTERNS = {name: re.compile(rx) for name, rx in PATTERNS.items()}

# One count per method, or per line where the name says "lines".
COUNTERS = [
    "non-empty bodies",
    "unmarshal bodies",
    "unmarshal with a loop",
    "unmarshal counter stuck",
    "unmarshal reads hoisted",
    "bodies with a loop",
    "bodies counter stuck",
    "while (name != null) bodies",
    "while (anything != null) bodies",
    "allocation before while (x != null) bodies",
    "call before while (x != null) bodies",
    "undeclared result bodies",
    "undeclared result bodies, InjectFix lines included",
    "if (..) return result lines",
    "if (.. == null) return result lines",
    "if (.. == null) return result lines, no parentheses",
    "WRONG-LOGIC marked bodies",
    "suspect marked bodies",
    "coverage-only marked bodies",
]

LOOP_HEAD = re.compile(r"\s*(while \(|do\s*$|for \()")
UNMARSHAL = re.compile(r"\bunmarshal\(Octets \w+(, byte \w+)?\) \{\s*$")
NONNULL_LOOP = re.compile(r"\s*while \((.+) != null\)\s*$")
NAME_CHAIN = re.compile(r"[\w.<>]+")
ASSIGN = re.compile(r"(?:var |[\w<>\[\].]+ )?([\w.]+) = (.*);$")
MARKER = re.compile(r"// \[recovery: ([\w-]+)")
RESULT_NAME = re.compile(r"(?<![\w.])(result\d*)\b")
GUARD_RETURN = re.compile(r"if \((.*)\) return result\d*;$")
PATCH_GUARD = re.compile(r"patch\d* == null")


def methods(lines):
    """Yield (rva, signature, body lines) of every method with a multi-line body.

    The disassembly comment is left out of the body.
    """
    body = None
    signature = rva = indent = ""
    in_disasm = False
    for line in lines:
        if body is None:
            stripped = line.lstrip()
            if stripped.startswith("// RVA:"):
                indent = line[: len(line) - len(stripped)]
                rva = stripped.split()[2]
                body, signature, in_disasm = [], "", False
        elif not signature:
            signature = line
            text = line.rstrip()
            if text.endswith("}") or not text.endswith("{"):
                body = None
        elif line.rstrip("\n") == indent + "}":
            yield rva, signature, body
            body = None
        elif in_disasm:
            in_disasm = line.strip() != "*/"
        elif line.lstrip().startswith("/* Disassembly"):
            in_disasm = True
        else:
            body.append(line)


def loops(body):
    """Yield (line index, text inside the loop) for every structured loop."""
    for i, line in enumerate(body):
        if not LOOP_HEAD.match(line):
            continue
        indent = len(line) - len(line.lstrip())
        j = i + 1
        if j < len(body) and body[j].strip() == "{":
            j += 1
        start = j
        while j < len(body) and not (
            len(body[j]) - len(body[j].lstrip()) == indent
            and body[j].lstrip().startswith("}")
        ):
            j += 1
        yield i, "".join(body[start:j])


def unmarshal_counter_stuck(before, inner):
    """`a = b - 1` in the loop, `var a = b` before it, and `b` never written."""
    return any(
        a != b
        and re.search(r"var %s = %s;" % (a, b), before)
        and not re.search(r"^\s*%s (=|-=)" % b, inner, re.M)
        for a, b in re.findall(r"^\s*(\w+) = (\w+) - 1;", inner, re.M)
    )


def counter_stuck(before, inner):
    """The same for any constant step and either direction."""
    return any(
        a != b
        and re.search(r"(var|int|long|nint) %s = %s;" % (a, b), before)
        and not re.search(r"^\s*%s (=|-=|\+=)" % b, inner, re.M)
        and not re.search(r"\b%s(\+\+|--)" % b, inner)
        for a, b in re.findall(r"^\s*(\w+) = (\w+) [-+] \d+;", inner, re.M)
    )


def reads_undeclared_result(signature, text):
    """A `result*` name that is read but neither declared nor assigned."""
    for name in set(RESULT_NAME.findall(text)):
        if re.search(r"\b%s\b" % name, signature):
            continue
        declared = (
            r"(\bvar\s+%(n)s\b"
            r"|^\s*(?!return\b)[\w.<>\[\],]+\??\s+%(n)s\s*(=|;)"
            r"|\bout\s+[\w.]+\s+%(n)s\b"
            r"|\(T?\s*var\s+%(n)s\b)"
        ) % {"n": name}
        if re.search(declared, text, re.M):
            continue
        if not re.search(r"^\s*%s\s*=[^=]" % name, text, re.M):
            return True
    return False


def measure(signature, body, totals):
    """Add one method to `totals`; return its recovery markers."""
    # The `patch.__Gen_Wrap_N` arm of an InjectFix wrapper is not the method.
    own = [l for l in body if "__Gen_Wrap" not in l and "GetPatch(" not in l]
    text = "".join(own)
    totals["non-empty bodies"] += 1
    for name, rx in PATTERNS.items():
        found = len(rx.findall(text))
        if found:
            totals[name, "occ"] += found
            totals[name, "methods"] += 1
    markers = sorted(set(MARKER.findall(text)))
    for marker in markers:
        totals[marker + " marked bodies"] += 1

    found_loops = list(loops(body))
    if found_loops:
        totals["bodies with a loop"] += 1
    if any(counter_stuck("".join(body[:i]), inner) for i, inner in found_loops):
        totals["bodies counter stuck"] += 1

    if UNMARSHAL.search(signature):
        totals["unmarshal bodies"] += 1
        if found_loops:
            # Only the first loop: a second one reads nothing that the first did not.
            i, inner = found_loops[0]
            before = "".join(body[:i])
            totals["unmarshal with a loop"] += 1
            if len(re.findall(r"\.pop\w*\(", before)) >= 2 and not re.search(
                r"\.pop\w*\(|unmarshal\(", inner
            ):
                totals["unmarshal reads hoisted"] += 1
            if unmarshal_counter_stuck(before, inner):
                totals["unmarshal counter stuck"] += 1

    nonnull = set()
    for i, line in enumerate(body):
        match = NONNULL_LOOP.match(line)
        if not match:
            continue
        subject = match.group(1)
        nonnull.add("while (anything != null) bodies")
        if NAME_CHAIN.fullmatch(subject):
            nonnull.add("while (name != null) bodies")
        previous = ASSIGN.match(body[i - 1].strip()) if i else None
        if previous and previous.group(1) == subject:
            value = previous.group(2)
            if value.startswith("new ") or "IL2CPP_Box" in value:
                nonnull.add("allocation before while (x != null) bodies")
            elif re.search(r"[\w>]\(", value):
                nonnull.add("call before while (x != null) bodies")
    for name in nonnull:
        totals[name] += 1

    if reads_undeclared_result(signature, text):
        totals["undeclared result bodies"] += 1
    if reads_undeclared_result(signature, "".join(body)):
        totals["undeclared result bodies, InjectFix lines included"] += 1

    for line in own:
        match = GUARD_RETURN.match(line.strip())
        if not match or PATCH_GUARD.fullmatch(match.group(1)):
            continue
        condition = match.group(1)
        totals["if (..) return result lines"] += 1
        if condition.endswith(" == null"):
            totals["if (.. == null) return result lines"] += 1
            if re.fullmatch(r"[^()]+", condition[: -len(" == null")]):
                totals["if (.. == null) return result lines, no parentheses"] += 1
    return markers


def scan(name, lines, totals, table):
    for rva, signature, body in methods(lines):
        markers = measure(signature, body, totals)
        if table:
            table.write("%s\t%s\t%s\n" % (name, rva, ",".join(markers) or "-"))


def report(totals):
    for name in COUNTERS:
        print("%-55s %d" % (name, totals[name]))
    for name in PATTERNS:
        print(
            "%-32s occ=%-7d methods=%d"
            % (name, totals[name, "occ"], totals[name, "methods"])
        )


def run(root, table_path):
    totals = collections.Counter()
    table = open(table_path, "w", encoding="utf-8") if table_path else None
    if table:
        table.write("file\trva\tmarkers\n")
    files = 0
    for folder, folders, names in os.walk(root):
        folders.sort()
        for file_name in sorted(names):
            if not file_name.endswith(".cs"):
                continue
            files += 1
            path = os.path.join(folder, file_name)
            with open(path, encoding="utf-8", errors="replace") as handle:
                scan(os.path.relpath(path, root), handle, totals, table)
    if table:
        table.close()
    if not totals["non-empty bodies"]:
        sys.exit("no method body in %d .cs files under %s" % (files, root))
    report(totals)


# ---------------------------------------------------------------- selftest

WHILE_X = "while (x != null)\n{\n}\n"

# counter -> (signature, body, value)
FIXTURES = {
    "non-empty bodies": ("void A() {", "return;\n", 1),
    "unmarshal bodies": ("Octets unmarshal(Octets oc) {", "return oc;\n", 1),
    "unmarshal with a loop": (
        "Octets unmarshal(Octets oc, byte k) {",
        "while (i > 0)\n{\n}\n",
        1,
    ),
    "unmarshal counter stuck": (
        "Octets unmarshal(Octets oc) {",
        "var n = oc.pop_int();\nvar p = n;\ndo\n{\n\tp = n - 1;\n} while (p != 0);\n",
        1,
    ),
    "unmarshal reads hoisted": (
        "Octets unmarshal(Octets oc) {",
        "var a = oc.pop_int();\nvar b = oc.pop_int();\nwhile (i > 0)\n{\n\ti = i - 1;\n}\n",
        1,
    ),
    "bodies with a loop": ("void A() {", "for (;;)\n{\n}\n", 1),
    "bodies counter stuck": (
        "void A() {",
        "int i = n;\nwhile (i < 9)\n{\n\ti = n + 2;\n}\n",
        1,
    ),
    "while (name != null) bodies": ("void A() {", "while (this.x != null)\n{\n}\n", 1),
    "while (anything != null) bodies": ("void A() {", "while (a[i] != null)\n{\n}\n", 1),
    "allocation before while (x != null) bodies": (
        "void A() {",
        "var x = new Foo();\n" + WHILE_X,
        1,
    ),
    "call before while (x != null) bodies": (
        "void A() {",
        "var x = this.Get<object>();\n" + WHILE_X,
        1,
    ),
    "undeclared result bodies": ("int A() {", "return result;\n", 1),
    "undeclared result bodies, InjectFix lines included": (
        "int A() {",
        "return patch == null ? result : patch.__Gen_Wrap_1(this);\n",
        1,
    ),
    "if (..) return result lines": (
        "int A() {",
        "if (i > 0) return result;\nif (patch == null) return result;\n",
        1,
    ),
    "if (.. == null) return result lines": (
        "int A() {",
        "if (this.Get() == null) return result2;\n",
        1,
    ),
    "if (.. == null) return result lines, no parentheses": (
        "int A() {",
        "if (this.x == null) return result;\n",
        1,
    ),
    "WRONG-LOGIC marked bodies": (
        "void A() {",
        "// [recovery: WRONG-LOGIC - 1 cfg violation]\n" * 2,
        1,
    ),
    "suspect marked bodies": ("void A() {", "// [recovery: suspect - 1 x]\n", 1),
    "coverage-only marked bodies": ("void A() {", "// [recovery: coverage-only]\n", 1),
}

# pattern -> (line, occurrences)
PATTERN_FIXTURES = {
    "goto": ("goto L1;", 1),
    "list_add_remnant(_version)": ("a._version = a._version + 1;", 2),
    "IL2CPP_RaiseException": ("IL2CPP_RaiseException();", 1),
    "eh_runtime(__cxa/_Unwind)": ("__cxa_begin_catch(); _Unwind_Resume();", 2),
    "IL2CPP_Box": ("IL2CPP_Box(a);", 1),
    "IL2CPP_InitMetadata": ("IL2CPP_InitMetadata(a);", 1),
    "IL2CPP_ClassInit": ("IL2CPP_ClassInit(a);", 1),
    "raw_call(fn_/fnptr)": ("fn_d9c800(); fnptr_0x1234();", 2),
    "__abi": ("a = __abi;", 1),
    "static_fields +184": ("a = static_fields +184;", 1),
    "+184 ))": ("a = (b +184));", 1),
    "pseudo_arg in_xN/in_v": ("a = in_x2 + in_v0;", 2),
    "raw_pointer void*.ptr_": ("a = void*.ptr_0x4761c58;", 1),
    "flag +306/+224 guard": ("if (*(a +306) & 1) return;", 1),
    "ternary with result": ("a = c ? result : d;", 1),
    "return result": ("return result;", 1),
    "default-local M x = default": ("M component = default;", 1),
    "array nint deref": ("a = *(nint*)(b);", 1),
}


def fixture(signature, body):
    """A method as a dump writes it, with a disassembly comment that must not count."""
    text = (
        "\t// RVA: 0x10 Offset: 0x10 VA: 0x10\n"
        "\tpublic " + signature + "\n"
        "\t\t/* Disassembly (ARM64, 1 instructions, 0x4 bytes):\n"
        "\t\t   0x10:  C0035FD6  RET  // goto return result; IL2CPP_Box(\n"
        "\t\t*/\n"
    )
    text += "".join("\t\t" + line + "\n" for line in body.splitlines())
    return (text + "\t}\n").splitlines(True)


def selftest():
    failed = []

    def check(what, got, want):
        if got != want:
            failed.append("%s: got %r, want %r" % (what, got, want))

    check("every counter has a fixture", sorted(FIXTURES), sorted(COUNTERS))
    check("every pattern has a fixture", sorted(PATTERN_FIXTURES), sorted(PATTERNS))
    for name, (signature, body, want) in FIXTURES.items():
        totals = collections.Counter()
        scan("t.cs", fixture(signature, body), totals, None)
        check(name, totals[name], want)
    for name, (line, want) in PATTERN_FIXTURES.items():
        totals = collections.Counter()
        scan("t.cs", fixture("void A() {", line), totals, None)
        check(name, (totals[name, "occ"], totals[name, "methods"]), (want, 1))

    # A clean body counts as a body and as nothing else.
    totals = collections.Counter()
    scan("t.cs", fixture("void A() {", "this.x = 1;\n"), totals, None)
    check("clean body", dict(totals), {"non-empty bodies": 1})

    # A one-line body is not a method with statements.
    totals = collections.Counter()
    empty = ["\t// RVA: 0x20 Offset: 0x20 VA: 0x20\n", "\tpublic void B() { }\n"]
    scan("t.cs", empty, totals, None)
    check("empty body", dict(totals), {})

    table = io.StringIO()
    both = fixture(
        "void A() {",
        "// [recovery: suspect - 1 x]\n// [recovery: WRONG-LOGIC - 1 y]\n",
    )
    scan("d/t.cs", both + fixture("void B() {", "return;\n"), collections.Counter(), table)
    check(
        "table",
        table.getvalue(),
        "d/t.cs\t0x10\tWRONG-LOGIC,suspect\nd/t.cs\t0x10\t-\n",
    )

    for message in failed:
        print("FAIL " + message)
    if failed:
        sys.exit(1)
    print("selftest: %d counters ok" % (len(COUNTERS) + len(PATTERNS)))


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("root", nargs="?", help="folder of .cs files, read recursively")
    parser.add_argument("--table", help="write file, RVA and markers of every method")
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args()
    if args.selftest:
        selftest()
    elif args.root:
        run(args.root, args.table)
    else:
        parser.error("give a folder or --selftest")


if __name__ == "__main__":
    main()
