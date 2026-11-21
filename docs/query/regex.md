# Regular expressions

`urdr-xsd-regex` implements the regular expressions of `fn:matches`,
`fn:replace`, `fn:tokenize` and `fn:analyze-string`. XPath does not use
the regex syntax most programmers know (Perl's); it uses the one from XML
Schema, with a few XPath additions. This crate reads that dialect, checks
it, and rewrites it into the syntax of a Rust regex engine.

## The dialect

The syntax is XML Schema 1.1, Part 2, appendix G, plus what *Functions and
Operators 3.1*, section 5.6.1, adds:

- `^` and `$` anchors (they may even carry a quantifier, as in `^?`);
- non-capturing groups `(?:...)`;
- reluctant quantifiers `*?`, `+?`, `??`, `{n,m}?`;
- back-references `\1` to `\99`.

From XML Schema it keeps character class subtraction (`[a-z-[aeiou]]`),
Unicode blocks (`\p{IsGreek}`), the XML name escapes `\i` and `\c`, and
`\w` defined as "anything but punctuation, separators and other". Where
XML Schema 1.0 and 1.1 differ, 1.1 applies: a `-` may stand for itself
after a range, as in `[a-c-x]`. Anything outside the dialect, such as
lookahead `(?=...)`, is an error `FORX0002`.

## Flags

| Flag | Meaning |
|---|---|
| `s` | `.` also matches newline characters |
| `m` | `^` and `$` match at the start and end of every line |
| `i` | letters match regardless of case |
| `x` | whitespace in the pattern is ignored, except inside `[...]` |
| `q` | the pattern is a literal string; in `fn:replace` so is the replacement |

Any other flag is an error `FORX0001`. The engines' own flags behave a
little differently from XPath's, so the translator applies the flags
itself, piece by piece:

- `i` folds the case of characters and ranges (`[a-c]` also matches `B`)
  but not of escapes: `\p{Lu}` still matches upper-case letters only.
- `m`: `^` does not match after a newline that ends the input, so
  `matches("a&#10;", "^$", "m")` is false.

## Two engines

The `regex` crate matches in time proportional to the input, whatever the
pattern; a hostile pattern cannot make a query run for hours. It has no
back-references and no lookaround, though, because those need
backtracking. Patterns that use a back-reference, or `^` in multi-line
mode, therefore run on `fancy-regex`, a backtracking engine, with a limit
of one million steps per match. A pattern that hits the limit fails with
`XPDY0130` instead of using the CPU without bound (decision D10).

A quantifier count too large to compile, as in `a{2147483647}`, is
compiled again for each input with its counts capped just above the
input's length. On that input the capped pattern matches exactly the same
strings.

## Compiled patterns are reused

Compiling a pattern can take far longer than matching it: `[^\p{L}\p{N}]+`
takes about a third of a millisecond to compile, because each Unicode
class becomes a large automaton, and about a microsecond to match a short
text. 1,000 calls of `fn:replace` with it took 350 ms before and 10 ms
since. A query that calls
`fn:replace` once per node would spend nearly all its time compiling the
same pattern. So the functions keep the last 64 patterns each thread
compiled, by pattern and flags, and reuse them; when 64 are kept, the
next new one clears the list. A compiled pattern matches the same way
every time, so this changes no result. Patterns that fail to compile are
not kept.

## API

```rust
let re = urdr_xsd_regex::Regex::new("(\\d+)-(\\d+)", "")?;
assert!(re.is_match("10-20")?);
assert_eq!(re.replace("10-20", "$2-$1")?, "20-10");
assert_eq!(re.tokenize("a,b")?, vec!["a,b"]);
let matches = re.matches("1-2 3-4")?; // byte ranges per group
```

Errors carry their W3C code: `FORX0001` (flags), `FORX0002` (pattern),
`FORX0003` (`replace` or `tokenize` with a pattern that matches the empty
string), `FORX0004` (replacement string), `XPDY0130` (step limit).

## Tests

`tests/qt3_regex.rs` runs the QT3 sets `fn-matches`, `fn-matches.re`,
`fn-replace` and `fn-tokenize` through a small evaluator that knows just
enough XPath for those tests (string functions, `every`/`some`, `let`,
`for`, `if`). All 1,292 cases it can evaluate pass; the 34 others need
features such as `fn:analyze-string` results, `xs:` constructors or
higher-order functions, and are covered once the full evaluator exists.
