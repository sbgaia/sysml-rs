# How the parser works

SysML and KerML share a recursive descent parser. The syntax crate builds a tree.
The semantics crate turns that tree into model elements.

## Follow a file through the code

1. The scanner in `syntax/src/lexer.rs` splits the text into tokens that borrow the input. Keywords and punctuation
   are listed in `syntax/src/words.rs`.
2. The parser in `syntax/src/full/hand/` recognizes the tokens. Both languages share namespaces and expressions.
   Types, declarations and behaviors depend on the language and on the enclosing body.
3. The result is a list of nodes in postorder. Each node has a label, a range of tokens and the index of its first
   descendant. The last node is the root.
4. The builder in `semantics/src/builder.rs` walks the tree and creates elements. The rules in
   `semantics/src/builder/hand/` say what each label creates, which properties it sets and which names it refers to.

The parser never changes a model. When an alternative fails, it goes back to a saved token position and drops the
nodes added since. The work already done still counts toward the limit.

## Change the syntax

Start with clause 8.2 of [KerML 1.0](https://www.omg.org/spec/KerML/1.0/PDF) or
[SysML 2.0](https://www.omg.org/spec/SysML/2.0/Language/PDF).

- Add a keyword or symbol to `words.rs`. `is_name` decides whether a language also accepts the word as a name.
- Add a node label to `syntax/src/full/labels.rs` in alphabetical order and give it a rule in the builder.
  A label without a rule makes construction fail with `missing instruction`.
- Compare nodes by label. A rule index can change whenever a label is added.
- Leave scope, ordering and deferred assignments to the walk in `builder.rs`.

### The word `new`

`new` starts a constructor such as `new Drone()`. SysML §8.2.2.1.2 and KerML §8.2.2.6 leave it out of the reserved
words, so `part new;` is also valid. In an expression `new` starts a constructor when a name or `$` follows it.
Otherwise it is a name.

## Operators and parentheses

KerML §8.2.5.8.1, Table 6 gives the precedence of the operators. The parser follows it, from the loosest to the
tightest.

| Operators | Right operand |
|---|---|
| `if ? else` | An expression in each branch |
| `??` | A value |
| `implies` | A value |
| `\|` `or` | A value |
| `xor` | A value |
| `&` `and` | A value |
| `==` `!=` `===` `!==` | A value |
| `istype` `hastype` `@` `@@` `as` `meta` | The name of a type |
| `<` `>` `<=` `>=` | A value |
| `..` | A value |
| `+` `-` | A value |
| `*` `/` `%` | A value |
| `^` `**` | A value |

`^` and `**` group from the right. The other binary operators group from the left.

A type operator takes a type name on its right, so arithmetic cannot continue after it. The parser rejects
`c as T + d` and `if a ? b else c as T + d` at the `+`. Add parentheses to say what you mean.

| Meaning | Write |
|---|---|
| Add to the result of the conditional | `(if a ? b else c as T) + d` |
| Add in the `else` branch only | `if a ? b else (c as T) + d` |

Arithmetic before a type operator needs no parentheses. In `if a ? b else c + d as T` the cast applies to `c + d`.

## Full and compact trees

By default an expression has a node for every precedence level it passes through, even when a level has no operator.
The Cargo feature `compact-expressions` of `sysml-rs-syntax` leaves out a level whose only child covers the same tokens.
Nodes for operators stay, and so does the outer `OwnedExpression`.

The feature changes the number of nodes and their indices. Leave it off if your code depends on them. To try it with the
command line, run this from the repository root.

```sh
cargo run --release -p sysml-rs-cli --features sysml-syntax/compact-expressions -- check model.sysml
```

## Errors

A syntax error points at the furthest token the parser reached. `syntax/src/full/diagnostics/hand.rs` lists what could
follow there, and `syntax/src/full/remedies.rs` suggests a correction. The list has examples and can be incomplete.

To find later mistakes, `parse_detailed` repairs a private copy of the text and parses it again. It reports up to 20
syntax errors for a file and never returns a tree for text that needed a repair.

## Limits

| Limit for one file | Value |
|---|---|
| Size | 16 MiB |
| Tokens | 1,000,000 |
| Tree nodes | 4,000,000 |
| Nesting levels | 16,384 |

Bodies, expressions and operands each use nesting levels, so an expression can reach the limit with fewer parentheses
than the table suggests. The amount of parsing work is also limited in proportion to the number of tokens.

Up to 32 levels run on the caller's stack. A deeper file is parsed again on a thread with a 64 MiB stack for up to 2,048
levels, then with 512 MiB for the maximum. If such a thread cannot start, the file is rejected. A nesting or work limit
gives the error `syntax work limit`. It does not mean that the text breaks a rule of the language.

## Test a change

```sh
cargo test -p sysml-rs-syntax
cargo test -p sysml-rs-syntax --features compact-expressions
cargo test -p sysml-rs-semantics
```

Test accepted and rejected text in both languages when they share the syntax. For an error, check its position and
suggestion too. Then run the [checks for every change](../CONTRIBUTING.md#make-a-change).
