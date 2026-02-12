# basinterp

A tiny BASIC-like interpreter written in Rust.

- Source: `src/main.rs`
- Runtime input: read from `stdin`
- Output: written to `stdout`

For Japanese documentation, see [README.ja.md](README.ja.md).

## Quick Start

```bash
cargo run < program.bas
```

Interactive REPL:

```bash
cargo run
```

REPL exits with `SYSTEM`.

Example:

```text
10 DIM A(3)
20 A(1) := 10
30 A(2) := A(1) + 5
40 PRINT USING "0000"; A(2)
50 END
```

INPUT sample program: `input_sample.bas`

```text
10 REM INPUT / INPUT$ SAMPLE
20 PRINT "NUMBER A,B? ";
30 INPUT A, B
100 PRINT "NAME, CITY? ";
110 INPUT$ NAME$, CITY$
160 PRINT "CSV (N,S$)? ";
170 INPUT N, S$
230 PRINT "TYPE K THEN ENTER TO QUIT: ";
240 IF INBUF() > 0 THEN 260 ELSE 250
250 SLEEP(10)
255 GOTO 240
260 IF GETBUF$() = "K" THEN 280 ELSE 240
300 END
```

How to use in REPL (paste from terminal):

1. Run `cargo run`
2. Paste all lines from `input_sample.bas`
3. Type `RUN`
4. Enter inputs when prompted
   - `NUMBER A,B?` -> `12,34`
   - `NAME, CITY?` -> `Taro,Tokyo`
   - `CSV (N,S$)?` -> `7,hello`
   - `TYPE K THEN ENTER TO QUIT:` -> `K` then Enter

## Language Specification

### General Rules

- Each program line starts with a numeric line number.
- Execution order is ascending by line number.
- If the same line number appears multiple times, the last one wins.
- Commands/syntax keywords are case-insensitive (`print`, `Print`, `PRINT` are equivalent).
- Unknown or malformed lines are ignored during parsing.

### Types

- Integer: 32-bit signed (`i32`)
- Floating-point: 64-bit (`f64`)
- String
- One-dimensional array (`DIM`)

### Expressions

Expressions are supported in assignment, `PRINT`, and `IF`.

- Numeric literals: `123`, `3.14`
- String literals: `"hello"`, `'hello'`
- Variables: `A`, `COUNT_1`, `NAME$`
- Array element access: `A(1)`, `S$(2)`
- Numeric operators: `+`, `-`, `*`, `/`, unary `-`
- Parentheses: `( ... )`

String escapes in literals use `\`: `\n`, `\t`, `\\`, `\"`, `\'`.

### Assignment

- Scalar assignment: `<line> <var> := <expr>`
- Array element assignment: `<line> <array>(<index_expr>) := <expr>`

### Array Declaration

- `<line> DIM <name>(<size_expr>)`
- Arrays are 1-based for indexing (`A(1)` is the first element).
- If `<name>` ends with `$`, default elements are empty strings; otherwise `0`.

### String Functions

- `ASC(s)`: code point of first character in `s`.
- `CHR$(n)`: one-character string from code point `n`.
- `LEN(s)`: character length of string `s`.
- `INSTR(s, sub)`: 1-based position of substring `sub` in `s`, or `0` if not found.
- `LEFT$(s, n)`: leftmost `n` characters.
- `RIGHT$(s, n)`: rightmost `n` characters.
- `MID$(s, start, len)`: substring from 1-based `start` with length `len`.
- `TRIM$(s)`: trims leading and trailing whitespace.
- `VAL(s)`: converts string to integer (`0` if parse fails).
- `STR$(n)`: converts integer to string.
- `UCASE$(s)`: uppercases ASCII letters.
- `LCASE$(s)`: lowercases ASCII letters.
- `REPLACE$(s, from, to)`: replaces all `from` with `to`.
- `HEX$(n)`: integer to uppercase hexadecimal string.
- `BIN$(n)`: integer to binary string.
- `DEC(s)`: parse decimal, `0x...`, or `0b...` string to integer (`0` on failure).
- `INBUF()`: number of bytes currently available in the terminal input buffer.
- `GETBUF$()`: reads one character from the input buffer; returns empty string if none.
  - In typical terminal canonical mode, buffered input becomes available after pressing Enter.

### Numeric / Math Functions

- `INT(x)`: floor to integer.
- `FRAC(x)`: fractional part (`x - floor(x)`).
- `ABS(x)`: absolute value.
- `SGN(x)`: sign (`-1`, `0`, `1`).
- `SQRT(x)`: square root (`x >= 0`).
- `RND()`: pseudo-random number in `[0, 1)`.
- `SLEEP(ms)`: blocks for `ms` milliseconds and returns `0`.
- `SIN(x)`, `COS(x)`, `TAN(x)`
- `ASIN(x)`, `ACOS(x)`, `ATAN(x)`
- `EXP(x)`, `LOG(x)` (base-10 log), `LN(x)` (natural log)
- `SEED <expr>`: sets random seed for `RND()`.

### Bitwise Functions

- `AND(a, b)`, `OR(a, b)`, `XOR(a, b)`
- `NOT(x)`
- `SHL(x, n)`, `SHR(x, n)` (`SHR` is logical right shift, zero-filled)

Bitwise operations first convert numeric arguments to integers by truncating the fractional part.
Shift count must be in `0..31`; values outside that range are treated as errors.

Out-of-range indexes are clipped. Non-positive length returns an empty string.

### Numeric Formatting (`USING`)

- Syntax: `<line> PRINT USING <picture_expr>; <value_expr>`
- `<picture_expr>` must evaluate to a string.
- `<value_expr>` must evaluate to an integer.
- Add a trailing `;` to suppress newline: `PRINT USING "000"; A;`
- Picture symbols:
  - `0`: zero-padded digit position
  - `#`: space-padded digit position
  - optional decimal point is allowed (fractional output is `0`/space because values are integers)
- Examples:
  - `PRINT USING "0000"; 42` -> `0042`
  - `PRINT USING "####"; 42` -> `  42`
  - `PRINT USING "00.00"; 12` -> `12.00`

### Input and Comments

- `<line> PRINT <expr>;` prints without newline (useful for prompts).
- `<line> INPUT <var1>, <var2>, ...` reads one line and assigns comma-separated values.
  - Numeric variables parse as integers.
  - `$` variables are assigned as strings.
- `<line> INPUT$ <var1$>, <var2$>, ...` reads one line and assigns raw strings.
- `REM ...` and `' ...` are comments.

### DATA / READ / RESTORE

- `<line> DATA <item1>, <item2>, ...` stores constant data items.
- `<line> READ <target1>, <target2>, ...` reads items sequentially into variables/array elements.
- `<line> RESTORE` resets the read position to the start of all `DATA`.
- If data runs out, runtime error: `?ERROR 13 OUT OF DATA ERROR IN <line>`.

### Control Flow

- `<line> IF <expr> <op> <expr> THEN <line> [ELSE <line>]`
  - supported `<op>`: `=`, `>`, `>=`, `<`, `<=`
- `<line> FOR <var> := <start_expr> TO <end_expr> [STEP <step_expr>]`
- `<line> NEXT <var>`
- `<line> GOSUB <line>`
- `<line> RETURN`
- `<line> GOTO <line>`
- `<line> END`

### User Function

- `<line> DEF FNname(arg) = <expr>`
- Call as `FNname(value)` in expressions.
- `arg` is local only during function evaluation; other variables are global references.

`FOR/NEXT` supports nesting and does not have a fixed nesting limit (practically limited by memory).
If `STEP` is omitted, it defaults to `1`. `STEP 0` is an error.
`STEP` is evaluated once when entering the `FOR` line and fixed for that loop frame.

### REPL Commands

- `RUN`: execute stored line-numbered program
- `LIST`: print all stored program lines (displayed in uppercase)
- `LIST line`: print only the specified line
- `LIST start-end`: print lines from `start` to `end` (inclusive)
- `LIST start-`: print lines from `start` to the end
- `NEW`: clear stored program
- `SYSTEM`: exit REPL

## Notes and Limitations

- Numeric evaluation supports both integer and floating-point values.
- `+` does not concatenate strings.
- Runtime errors are reported with code, name, and line number:
  - Example: `?ERROR 10 STEP ZERO ERROR IN 120`
  - Current codes: `10` (`STEP ZERO ERROR`), `11` (`NEXT ERROR`), `12` (`RETURN ERROR`), `13` (`OUT OF DATA ERROR`)
- Unsupported operations (type mismatch, undefined variable, missing array, out-of-range index, division by zero, invalid function args, invalid `USING` picture) cause that expression/command to fail; assignment/`PRINT` then have no effect, and `IF` is treated as false.
