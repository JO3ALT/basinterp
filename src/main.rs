use std::collections::{BTreeMap, HashMap};
use std::ffi::c_void;
use std::io::{self, BufRead, IsTerminal, Write};
use std::os::fd::AsRawFd;
use std::process::Command as ProcessCommand;
use std::thread;
use std::time::Duration;
// Linux/WSL ioctl request for bytes available on fd.
const FIONREAD: u64 = 0x541B;
const F_GETFL: i32 = 3;
const F_SETFL: i32 = 4;
const O_NONBLOCK: i32 = 0x800;

unsafe extern "C" {
    fn ioctl(fd: i32, request: u64, argp: *mut i32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    fn read(fd: i32, buf: *mut c_void, count: usize) -> isize;
}

#[derive(Debug, Clone)]
struct ProgramLine {
    line_number: usize,
    command: Command,
}

#[derive(Debug, Clone)]
enum Command {
    Print(Expr, bool),
    PrintUsing(Expr, Expr, bool),
    Input(Vec<String>),
    InputStr(Vec<String>),
    Data(Vec<Value>),
    Read(Vec<LValue>),
    Restore,
    Seed(Expr),
    DefFn(String, String, Expr),
    Assign(LValue, Expr),
    Dim(String, Expr),
    For(String, Expr, Expr, Option<Expr>),
    Next(String),
    Gosub(usize),
    Return,
    Rem,
    IfThen(Expr, CompareOp, Expr, usize, Option<usize>),
    Goto(usize),
    End,
}

#[derive(Debug, Clone, Copy)]
enum CompareOp {
    Eq,
    Gt,
    Ge,
    Lt,
    Le,
}

#[derive(Debug, Clone)]
enum LValue {
    Var(String),
    ArrayElem(String, Expr),
}

#[derive(Debug, Clone)]
enum Expr {
    Number(f64),
    StrLiteral(String),
    Var(String),
    Index(String, Box<Expr>),
    FuncCall(String, Vec<Expr>),
    UnaryMinus(Box<Expr>),
    Add(Box<Expr>, Box<Expr>),
    Sub(Box<Expr>, Box<Expr>),
    Mul(Box<Expr>, Box<Expr>),
    Div(Box<Expr>, Box<Expr>),
}

#[derive(Debug, Clone, PartialEq)]
enum Value {
    Int(i32),
    Float(f64),
    Str(String),
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    String(String),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    LParen,
    RParen,
    Comma,
}

fn tokenize_expr(input: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        match chars[i] {
            c if c.is_whitespace() => i += 1,
            '+' => {
                tokens.push(Token::Plus);
                i += 1;
            }
            '-' => {
                tokens.push(Token::Minus);
                i += 1;
            }
            '*' => {
                tokens.push(Token::Star);
                i += 1;
            }
            '/' => {
                tokens.push(Token::Slash);
                i += 1;
            }
            '(' => {
                tokens.push(Token::LParen);
                i += 1;
            }
            ')' => {
                tokens.push(Token::RParen);
                i += 1;
            }
            ',' => {
                tokens.push(Token::Comma);
                i += 1;
            }
            '"' | '\'' => {
                let quote = chars[i];
                i += 1;
                let mut out = String::new();
                while i < chars.len() {
                    let ch = chars[i];
                    if ch == '\\' {
                        i += 1;
                        if i >= chars.len() {
                            return None;
                        }
                        let esc = chars[i];
                        let decoded = match esc {
                            'n' => '\n',
                            't' => '\t',
                            '\\' => '\\',
                            '"' => '"',
                            '\'' => '\'',
                            other => other,
                        };
                        out.push(decoded);
                        i += 1;
                        continue;
                    }
                    if ch == quote {
                        i += 1;
                        tokens.push(Token::String(out));
                        break;
                    }
                    out.push(ch);
                    i += 1;
                }
                if !matches!(tokens.last(), Some(Token::String(_))) {
                    return None;
                }
            }
            c if c.is_ascii_digit() => {
                let start = i;
                i += 1;
                let mut dot_seen = false;
                while i < chars.len()
                    && (chars[i].is_ascii_digit() || (!dot_seen && chars[i] == '.'))
                {
                    if chars[i] == '.' {
                        dot_seen = true;
                    }
                    i += 1;
                }
                let n: f64 = input[start..i].parse().ok()?;
                tokens.push(Token::Number(n));
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let start = i;
                i += 1;
                while i < chars.len()
                    && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '$')
                {
                    i += 1;
                }
                tokens.push(Token::Ident(input[start..i].to_string()));
            }
            _ => return None,
        }
    }

    Some(tokens)
}

fn parse_expr(input: &str) -> Option<Expr> {
    let tokens = tokenize_expr(input)?;
    if tokens.is_empty() {
        return None;
    }

    let mut parser = ExprParser::new(tokens);
    let expr = parser.parse_expression()?;
    if parser.is_eof() {
        Some(expr)
    } else {
        None
    }
}

fn normalize_builtin_name(name: &str) -> Option<&'static str> {
    if name.eq_ignore_ascii_case("ASC") {
        Some("ASC")
    } else if name.eq_ignore_ascii_case("CHR$") {
        Some("CHR$")
    } else if name.eq_ignore_ascii_case("INT") {
        Some("INT")
    } else if name.eq_ignore_ascii_case("FRAC") {
        Some("FRAC")
    } else if name.eq_ignore_ascii_case("SIN") {
        Some("SIN")
    } else if name.eq_ignore_ascii_case("COS") {
        Some("COS")
    } else if name.eq_ignore_ascii_case("TAN") {
        Some("TAN")
    } else if name.eq_ignore_ascii_case("ASIN") {
        Some("ASIN")
    } else if name.eq_ignore_ascii_case("ACOS") {
        Some("ACOS")
    } else if name.eq_ignore_ascii_case("ATAN") {
        Some("ATAN")
    } else if name.eq_ignore_ascii_case("EXP") {
        Some("EXP")
    } else if name.eq_ignore_ascii_case("LOG") {
        Some("LOG")
    } else if name.eq_ignore_ascii_case("LN") {
        Some("LN")
    } else if name.eq_ignore_ascii_case("ABS") {
        Some("ABS")
    } else if name.eq_ignore_ascii_case("SGN") {
        Some("SGN")
    } else if name.eq_ignore_ascii_case("SQRT") {
        Some("SQRT")
    } else if name.eq_ignore_ascii_case("RND") {
        Some("RND")
    } else if name.eq_ignore_ascii_case("SLEEP") {
        Some("SLEEP")
    } else if name.eq_ignore_ascii_case("LEN") {
        Some("LEN")
    } else if name.eq_ignore_ascii_case("INSTR") {
        Some("INSTR")
    } else if name.eq_ignore_ascii_case("LEFT$") {
        Some("LEFT$")
    } else if name.eq_ignore_ascii_case("RIGHT$") {
        Some("RIGHT$")
    } else if name.eq_ignore_ascii_case("MID$") {
        Some("MID$")
    } else if name.eq_ignore_ascii_case("TRIM$") {
        Some("TRIM$")
    } else if name.eq_ignore_ascii_case("UCASE$") {
        Some("UCASE$")
    } else if name.eq_ignore_ascii_case("LCASE$") {
        Some("LCASE$")
    } else if name.eq_ignore_ascii_case("REPLACE$") {
        Some("REPLACE$")
    } else if name.eq_ignore_ascii_case("VAL") {
        Some("VAL")
    } else if name.eq_ignore_ascii_case("STR$") {
        Some("STR$")
    } else if name.eq_ignore_ascii_case("HEX$") {
        Some("HEX$")
    } else if name.eq_ignore_ascii_case("DEC") {
        Some("DEC")
    } else if name.eq_ignore_ascii_case("BIN$") {
        Some("BIN$")
    } else if name.eq_ignore_ascii_case("INBUF") {
        Some("INBUF")
    } else if name.eq_ignore_ascii_case("GETBUF$") {
        Some("GETBUF$")
    } else {
        None
    }
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() < prefix.len() {
        return None;
    }
    let head = s.get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix) {
        s.get(prefix.len()..)
    } else {
        None
    }
}

fn find_ci(haystack: &str, needle: &str) -> Option<usize> {
    haystack
        .to_ascii_uppercase()
        .find(&needle.to_ascii_uppercase())
}

fn parse_if_condition(cond_src: &str) -> Option<(Expr, CompareOp, Expr)> {
    let ops = [
        (">=", CompareOp::Ge),
        ("<=", CompareOp::Le),
        ("=", CompareOp::Eq),
        (">", CompareOp::Gt),
        ("<", CompareOp::Lt),
    ];
    for (op_text, op_kind) in ops {
        if let Some(pos) = cond_src.find(op_text) {
            let left_src = cond_src[..pos].trim();
            let right_src = cond_src[pos + op_text.len()..].trim();
            if left_src.is_empty() || right_src.is_empty() {
                return None;
            }
            let left_expr = parse_expr(left_src)?;
            let right_expr = parse_expr(right_src)?;
            return Some((left_expr, op_kind, right_expr));
        }
    }
    None
}

fn is_valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let first = match chars.next() {
        Some(c) => c,
        None => return false,
    };
    if !first.is_ascii_alphabetic() && first != '_' {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

struct ExprParser {
    tokens: Vec<Token>,
    pos: usize,
}

impl ExprParser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn peek_n(&self, n: usize) -> Option<&Token> {
        self.tokens.get(self.pos + n)
    }

    fn consume(&mut self) -> Option<Token> {
        let t = self.tokens.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn parse_expression(&mut self) -> Option<Expr> {
        let mut left = self.parse_term()?;
        loop {
            match self.peek() {
                Some(Token::Plus) => {
                    self.consume();
                    let right = self.parse_term()?;
                    left = Expr::Add(Box::new(left), Box::new(right));
                }
                Some(Token::Minus) => {
                    self.consume();
                    let right = self.parse_term()?;
                    left = Expr::Sub(Box::new(left), Box::new(right));
                }
                _ => break,
            }
        }
        Some(left)
    }

    fn parse_term(&mut self) -> Option<Expr> {
        let mut left = self.parse_factor()?;
        loop {
            match self.peek() {
                Some(Token::Star) => {
                    self.consume();
                    let right = self.parse_factor()?;
                    left = Expr::Mul(Box::new(left), Box::new(right));
                }
                Some(Token::Slash) => {
                    self.consume();
                    let right = self.parse_factor()?;
                    left = Expr::Div(Box::new(left), Box::new(right));
                }
                _ => break,
            }
        }
        Some(left)
    }

    fn parse_factor(&mut self) -> Option<Expr> {
        match self.peek()? {
            Token::Minus => {
                self.consume();
                let inner = self.parse_factor()?;
                Some(Expr::UnaryMinus(Box::new(inner)))
            }
            Token::Number(_) => {
                if let Token::Number(n) = self.consume()? {
                    Some(Expr::Number(n))
                } else {
                    None
                }
            }
            Token::String(_) => {
                if let Token::String(s) = self.consume()? {
                    Some(Expr::StrLiteral(s))
                } else {
                    None
                }
            }
            Token::Ident(_) => {
                if matches!(self.peek_n(1), Some(Token::LParen)) {
                    let name = if let Token::Ident(name) = self.consume()? {
                        name
                    } else {
                        return None;
                    };
                    self.consume();
                    let mut args = Vec::new();
                    if !matches!(self.peek(), Some(Token::RParen)) {
                        loop {
                            args.push(self.parse_expression()?);
                            match self.peek() {
                                Some(Token::Comma) => {
                                    self.consume();
                                }
                                Some(Token::RParen) => break,
                                _ => return None,
                            }
                        }
                    }
                    match self.consume() {
                        Some(Token::RParen) => {
                            if let Some(normalized) = normalize_builtin_name(&name) {
                                Some(Expr::FuncCall(normalized.to_string(), args))
                            } else if name.to_ascii_uppercase().starts_with("FN") && args.len() == 1
                            {
                                Some(Expr::FuncCall(name.to_ascii_uppercase(), args))
                            } else if args.len() == 1 {
                                let idx = args.into_iter().next()?;
                                Some(Expr::Index(name, Box::new(idx)))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    }
                } else if let Token::Ident(name) = self.consume()? {
                    Some(Expr::Var(name))
                } else {
                    None
                }
            }
            Token::LParen => {
                self.consume();
                let e = self.parse_expression()?;
                match self.consume() {
                    Some(Token::RParen) => Some(e),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

fn parse_lvalue(src: &str) -> Option<LValue> {
    let trimmed = src.trim();
    if trimmed.ends_with(')') {
        let lparen = trimmed.find('(')?;
        let name = trimmed[..lparen].trim();
        let idx_src = trimmed[lparen + 1..trimmed.len() - 1].trim();
        if !is_valid_identifier(name) || idx_src.is_empty() {
            return None;
        }
        let idx = parse_expr(idx_src)?;
        return Some(LValue::ArrayElem(name.to_string(), idx));
    }

    if !is_valid_identifier(trimmed) {
        return None;
    }
    Some(LValue::Var(trimmed.to_string()))
}

fn split_commas_respecting_quotes(src: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut quote: Option<char> = None;

    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            if ch == '\\' {
                current.push(ch);
                i += 1;
                if i < chars.len() {
                    current.push(chars[i]);
                } else {
                    return None;
                }
            } else if ch == q {
                current.push(ch);
                quote = None;
            } else {
                current.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
            current.push(ch);
        } else if ch == ',' {
            out.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(ch);
        }
        i += 1;
    }

    if quote.is_some() {
        return None;
    }
    out.push(current.trim().to_string());
    Some(out)
}

fn parse_data_items(src: &str) -> Option<Vec<Value>> {
    let parts = split_commas_respecting_quotes(src)?;
    if parts.is_empty() {
        return Some(Vec::new());
    }

    let empty_vars: HashMap<String, Value> = HashMap::new();
    let empty_arrays: HashMap<String, Vec<Value>> = HashMap::new();
    let empty_functions: HashMap<String, (String, Expr)> = HashMap::new();
    let mut empty_stack: Vec<String> = Vec::new();
    let mut rng_state: u64 = 1;
    let mut out = Vec::new();
    for p in parts {
        if p.is_empty() {
            return None;
        }
        let expr = parse_expr(&p)?;
        let v = eval_expr(
            &expr,
            &empty_vars,
            &empty_arrays,
            &empty_functions,
            &mut empty_stack,
            &mut rng_state,
        )?;
        out.push(v);
    }
    Some(out)
}

fn parse_command(command_src: &str) -> Option<Command> {
    let line = command_src.trim();
    if line.is_empty() {
        return None;
    }

    if line.starts_with('\'') {
        return Some(Command::Rem);
    }
    if line.eq_ignore_ascii_case("REM") || strip_prefix_ci(line, "REM ").is_some() {
        return Some(Command::Rem);
    }

    if line.eq_ignore_ascii_case("END") {
        return Some(Command::End);
    }

    if let Some(rest) = strip_prefix_ci(line, "GOTO ") {
        return rest.trim().parse().ok().map(Command::Goto);
    }

    if let Some(rest) = strip_prefix_ci(line, "GOSUB ") {
        return rest.trim().parse().ok().map(Command::Gosub);
    }

    if line.eq_ignore_ascii_case("RETURN") || line.eq_ignore_ascii_case("RETRUN") {
        return Some(Command::Return);
    }

    if let Some(rest) = strip_prefix_ci(line, "INPUT$ ") {
        let fields = split_commas_respecting_quotes(rest.trim())?;
        if fields.is_empty() {
            return None;
        }
        let mut vars = Vec::new();
        for f in fields {
            let var = f.trim();
            if !is_valid_identifier(var) {
                return None;
            }
            vars.push(var.to_string());
        }
        return Some(Command::InputStr(vars));
    }

    if let Some(rest) = strip_prefix_ci(line, "INPUT ") {
        let fields = split_commas_respecting_quotes(rest.trim())?;
        if fields.is_empty() {
            return None;
        }
        let mut vars = Vec::new();
        for f in fields {
            let var = f.trim();
            if !is_valid_identifier(var) {
                return None;
            }
            vars.push(var.to_string());
        }
        return Some(Command::Input(vars));
    }

    if let Some(rest) = strip_prefix_ci(line, "DATA ") {
        let items = parse_data_items(rest.trim())?;
        return Some(Command::Data(items));
    }

    if let Some(rest) = strip_prefix_ci(line, "READ ") {
        let fields = split_commas_respecting_quotes(rest.trim())?;
        if fields.is_empty() {
            return None;
        }
        let mut targets = Vec::new();
        for f in fields {
            let t = parse_lvalue(&f)?;
            targets.push(t);
        }
        return Some(Command::Read(targets));
    }

    if line.eq_ignore_ascii_case("RESTORE") {
        return Some(Command::Restore);
    }

    if let Some(rest) = strip_prefix_ci(line, "SEED ") {
        let expr = parse_expr(rest.trim())?;
        return Some(Command::Seed(expr));
    }

    if let Some(rest) = strip_prefix_ci(line, "DEF ") {
        let rest = rest.trim();
        let eq_pos = rest.find('=')?;
        let lhs = rest[..eq_pos].trim();
        let body_src = rest[eq_pos + 1..].trim();
        if body_src.is_empty() {
            return None;
        }
        let lparen = lhs.find('(')?;
        if !lhs.ends_with(')') {
            return None;
        }
        let fname = lhs[..lparen].trim().to_ascii_uppercase();
        if !fname.starts_with("FN") || !is_valid_identifier(&fname) {
            return None;
        }
        let arg = lhs[lparen + 1..lhs.len() - 1].trim();
        if !is_valid_identifier(arg) {
            return None;
        }
        let body = parse_expr(body_src)?;
        return Some(Command::DefFn(fname, arg.to_string(), body));
    }

    if let Some(rest) = strip_prefix_ci(line, "PRINT ") {
        if let Some(using_rest) = strip_prefix_ci(rest, "USING ") {
            let mut body = using_rest.trim();
            let newline = !body.ends_with(';');
            if !newline {
                body = body[..body.len() - 1].trim_end();
            }
            let sep = body.find(';')?;
            let picture_src = body[..sep].trim();
            let value_src = body[sep + 1..].trim();
            if picture_src.is_empty() || value_src.is_empty() {
                return None;
            }
            let picture_expr = parse_expr(picture_src)?;
            let value_expr = parse_expr(value_src)?;
            return Some(Command::PrintUsing(picture_expr, value_expr, newline));
        }
        let mut body = rest.trim();
        let newline = !body.ends_with(';');
        if !newline {
            body = body[..body.len() - 1].trim_end();
        }
        return parse_expr(body).map(|e| Command::Print(e, newline));
    }

    if let Some(rest) = strip_prefix_ci(line, "DIM ") {
        let rest = rest.trim();
        let lparen = rest.find('(')?;
        if !rest.ends_with(')') {
            return None;
        }
        let name = rest[..lparen].trim();
        let size_src = rest[lparen + 1..rest.len() - 1].trim();
        if !is_valid_identifier(name) || size_src.is_empty() {
            return None;
        }
        let size_expr = parse_expr(size_src)?;
        return Some(Command::Dim(name.to_string(), size_expr));
    }

    if let Some(rest) = strip_prefix_ci(line, "FOR ") {
        let rest = rest.trim();
        let to_pos = find_ci(rest, " TO ")?;
        let left = rest[..to_pos].trim();
        let after_to = rest[to_pos + 4..].trim();
        let (end_src, step_src) = if let Some(step_pos) = find_ci(after_to, " STEP ") {
            (
                after_to[..step_pos].trim(),
                Some(after_to[step_pos + 6..].trim()),
            )
        } else {
            (after_to, None)
        };
        let assign_pos = left.find(":=")?;
        let var = left[..assign_pos].trim();
        let start_src = left[assign_pos + 2..].trim();
        if !is_valid_identifier(var) || start_src.is_empty() || end_src.is_empty() {
            return None;
        }
        let start_expr = parse_expr(start_src)?;
        let end_expr = parse_expr(end_src)?;
        let step_expr = match step_src {
            Some(src) if !src.is_empty() => Some(parse_expr(src)?),
            Some(_) => return None,
            None => None,
        };
        return Some(Command::For(
            var.to_string(),
            start_expr,
            end_expr,
            step_expr,
        ));
    }

    if let Some(rest) = strip_prefix_ci(line, "NEXT ") {
        let var = rest.trim();
        if !is_valid_identifier(var) {
            return None;
        }
        return Some(Command::Next(var.to_string()));
    }

    if let Some(rest) = strip_prefix_ci(line, "IF ") {
        let rest = rest.trim();
        let then_pos = find_ci(rest, " THEN ")?;
        let cond_src = rest[..then_pos].trim();
        let after_then = rest[then_pos + 6..].trim();
        let (then_src, else_src) = if let Some(else_pos) = find_ci(after_then, " ELSE ") {
            (
                after_then[..else_pos].trim(),
                Some(after_then[else_pos + 6..].trim()),
            )
        } else {
            (after_then, None)
        };
        let then_line: usize = then_src.parse().ok()?;
        let else_line: Option<usize> = match else_src {
            Some(src) => Some(src.parse().ok()?),
            None => None,
        };

        let (left_expr, op, right_expr) = parse_if_condition(cond_src)?;
        return Some(Command::IfThen(
            left_expr, op, right_expr, then_line, else_line,
        ));
    }

    let assign_pos = line.find(":=")?;
    let left_src = line[..assign_pos].trim();
    let right_src = line[assign_pos + 2..].trim();
    if left_src.is_empty() || right_src.is_empty() {
        return None;
    }
    let target = parse_lvalue(left_src)?;
    let value = parse_expr(right_src)?;
    Some(Command::Assign(target, value))
}

fn parse_program_line(raw_line: &str) -> Option<ProgramLine> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let line_number: usize = parts.next()?.parse().ok()?;
    let command_src = parts.next()?.trim();
    let command = parse_command(command_src)?;

    Some(ProgramLine {
        line_number,
        command,
    })
}

fn parse_program_from_strings<I>(raw_lines: I) -> Vec<ProgramLine>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    let mut line_map: BTreeMap<usize, Command> = BTreeMap::new();

    for raw in raw_lines {
        if let Some(parsed) = parse_program_line(raw.as_ref()) {
            line_map.insert(parsed.line_number, parsed.command);
        }
    }

    line_map
        .into_iter()
        .map(|(line_number, command)| ProgramLine {
            line_number,
            command,
        })
        .collect()
}

fn parse_program_from_map(line_map: &BTreeMap<usize, String>) -> Vec<ProgramLine> {
    line_map
        .iter()
        .filter_map(|(line_number, command_src)| {
            parse_command(command_src).map(|command| ProgramLine {
                line_number: *line_number,
                command,
            })
        })
        .collect()
}

fn value_to_string(v: &Value) -> String {
    match v {
        Value::Int(n) => n.to_string(),
        Value::Float(f) => {
            let mut s = format!("{:.12}", f);
            if s.contains('.') {
                while s.ends_with('0') {
                    s.pop();
                }
                if s.ends_with('.') {
                    s.push('0');
                }
            }
            s
        }
        Value::Str(s) => s.clone(),
    }
}

fn default_array_value(name: &str) -> Value {
    if name.ends_with('$') {
        Value::Str(String::new())
    } else {
        Value::Int(0)
    }
}

fn to_index_one_based(value: Value) -> Option<usize> {
    match value {
        Value::Int(n) if n >= 1 => Some(n as usize),
        Value::Float(f) if f >= 1.0 => Some(f.trunc() as usize),
        _ => None,
    }
}

fn to_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Int(n) => Some(*n as f64),
        Value::Float(f) => Some(*f),
        Value::Str(_) => None,
    }
}

fn format_integer_with_picture(value: i32, picture: &str) -> Option<String> {
    if picture.is_empty() {
        return None;
    }

    let mut split = picture.split('.');
    let int_part = split.next()?;
    let frac_part = split.next();
    if split.next().is_some() {
        return None;
    }

    if int_part.is_empty() || !int_part.chars().all(|c| c == '0' || c == '#') {
        return None;
    }
    if let Some(frac) = frac_part {
        if !frac.chars().all(|c| c == '0' || c == '#') {
            return None;
        }
    }

    let negative = value < 0;
    let digits = value.abs().to_string();
    let width = int_part.chars().count();

    let mut int_out: Vec<char> = vec![' '; width];
    let mut digits_iter = digits.chars().rev();
    for (i, p) in int_part.chars().rev().enumerate() {
        let pos = width - 1 - i;
        if let Some(d) = digits_iter.next() {
            int_out[pos] = d;
        } else {
            int_out[pos] = if p == '0' { '0' } else { ' ' };
        }
    }

    for d in digits_iter.rev() {
        int_out.insert(0, d);
    }

    let mut out: String = int_out.into_iter().collect();
    if negative {
        out = format!("-{}", out);
    }

    if let Some(frac) = frac_part {
        out.push('.');
        for p in frac.chars() {
            out.push(if p == '0' { '0' } else { ' ' });
        }
    }

    Some(out)
}

fn eval_expr(
    expr: &Expr,
    vars: &HashMap<String, Value>,
    arrays: &HashMap<String, Vec<Value>>,
    user_functions: &HashMap<String, (String, Expr)>,
    fn_stack: &mut Vec<String>,
    rng_state: &mut u64,
) -> Option<Value> {
    match expr {
        Expr::Number(n) => {
            if n.fract() == 0.0 && *n >= i32::MIN as f64 && *n <= i32::MAX as f64 {
                Some(Value::Int(*n as i32))
            } else {
                Some(Value::Float(*n))
            }
        }
        Expr::StrLiteral(s) => Some(Value::Str(s.clone())),
        Expr::Var(name) => vars.get(name).cloned(),
        Expr::Index(name, idx_expr) => {
            let idx = to_index_one_based(eval_expr(
                idx_expr,
                vars,
                arrays,
                user_functions,
                fn_stack,
                rng_state,
            )?)?;
            let arr = arrays.get(name)?;
            arr.get(idx - 1).cloned()
        }
        Expr::UnaryMinus(inner) => {
            match eval_expr(inner, vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Int(v) => Some(Value::Int(-v)),
                Value::Float(v) => Some(Value::Float(-v)),
                Value::Str(_) => None,
            }
        }
        Expr::Add(a, b) => {
            let l = eval_expr(a, vars, arrays, user_functions, fn_stack, rng_state)?;
            let r = eval_expr(b, vars, arrays, user_functions, fn_stack, rng_state)?;
            match (l, r) {
                (Value::Int(x), Value::Int(y)) => Some(Value::Int(x + y)),
                (x, y) => Some(Value::Float(to_f64(&x)? + to_f64(&y)?)),
            }
        }
        Expr::Sub(a, b) => {
            let l = eval_expr(a, vars, arrays, user_functions, fn_stack, rng_state)?;
            let r = eval_expr(b, vars, arrays, user_functions, fn_stack, rng_state)?;
            match (l, r) {
                (Value::Int(x), Value::Int(y)) => Some(Value::Int(x - y)),
                (x, y) => Some(Value::Float(to_f64(&x)? - to_f64(&y)?)),
            }
        }
        Expr::Mul(a, b) => {
            let l = eval_expr(a, vars, arrays, user_functions, fn_stack, rng_state)?;
            let r = eval_expr(b, vars, arrays, user_functions, fn_stack, rng_state)?;
            match (l, r) {
                (Value::Int(x), Value::Int(y)) => Some(Value::Int(x * y)),
                (x, y) => Some(Value::Float(to_f64(&x)? * to_f64(&y)?)),
            }
        }
        Expr::Div(a, b) => {
            let l = eval_expr(a, vars, arrays, user_functions, fn_stack, rng_state)?;
            let r = eval_expr(b, vars, arrays, user_functions, fn_stack, rng_state)?;
            match (l, r) {
                (Value::Int(_), Value::Int(0)) => None,
                (Value::Int(x), Value::Int(y)) => Some(Value::Int(x / y)),
                (x, y) => {
                    let d = to_f64(&y)?;
                    if d == 0.0 {
                        None
                    } else {
                        Some(Value::Float(to_f64(&x)? / d))
                    }
                }
            }
        }
        Expr::FuncCall(name, args) => eval_function(
            name,
            args,
            vars,
            arrays,
            user_functions,
            fn_stack,
            rng_state,
        ),
    }
}

fn eval_function(
    name: &str,
    args: &[Expr],
    vars: &HashMap<String, Value>,
    arrays: &HashMap<String, Vec<Value>>,
    user_functions: &HashMap<String, (String, Expr)>,
    fn_stack: &mut Vec<String>,
    rng_state: &mut u64,
) -> Option<Value> {
    match name {
        "ASC" => {
            if args.len() != 1 {
                return None;
            }
            let s = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Str(s) => s,
                Value::Int(_) | Value::Float(_) => return None,
            };
            let ch = s.chars().next()?;
            Some(Value::Int(ch as i32))
        }
        "CHR$" => {
            if args.len() != 1 {
                return None;
            }
            let code = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)?
            {
                Value::Int(n) => n,
                Value::Float(f) => f as i32,
                Value::Str(_) => return None,
            };
            let ch = char::from_u32(code as u32)?;
            Some(Value::Str(ch.to_string()))
        }
        "LEFT$" => {
            if args.len() != 2 {
                return None;
            }
            let s = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Str(s) => s,
                Value::Int(_) | Value::Float(_) => return None,
            };
            let n = match eval_expr(&args[1], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Int(n) => n,
                Value::Float(f) => f as i32,
                Value::Str(_) => return None,
            };
            if n <= 0 {
                return Some(Value::Str(String::new()));
            }
            let out: String = s.chars().take(n as usize).collect();
            Some(Value::Str(out))
        }
        "LEN" => {
            if args.len() != 1 {
                return None;
            }
            let s = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Str(s) => s,
                Value::Int(_) | Value::Float(_) => return None,
            };
            Some(Value::Int(s.chars().count() as i32))
        }
        "INSTR" => {
            if args.len() != 2 {
                return None;
            }
            let s = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Str(s) => s,
                Value::Int(_) | Value::Float(_) => return None,
            };
            let sub = match eval_expr(&args[1], vars, arrays, user_functions, fn_stack, rng_state)?
            {
                Value::Str(s) => s,
                Value::Int(_) | Value::Float(_) => return None,
            };
            if sub.is_empty() {
                return Some(Value::Int(1));
            }
            if let Some(byte_pos) = s.find(&sub) {
                let pos_1 = s[..byte_pos].chars().count() as i32 + 1;
                Some(Value::Int(pos_1))
            } else {
                Some(Value::Int(0))
            }
        }
        "RIGHT$" => {
            if args.len() != 2 {
                return None;
            }
            let s = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Str(s) => s,
                Value::Int(_) | Value::Float(_) => return None,
            };
            let n = match eval_expr(&args[1], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Int(n) => n,
                Value::Float(f) => f as i32,
                Value::Str(_) => return None,
            };
            if n <= 0 {
                return Some(Value::Str(String::new()));
            }
            let chars: Vec<char> = s.chars().collect();
            let len = chars.len();
            let take = n as usize;
            let start = len.saturating_sub(take);
            let out: String = chars[start..].iter().collect();
            Some(Value::Str(out))
        }
        "MID$" => {
            if args.len() != 3 {
                return None;
            }
            let s = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Str(s) => s,
                Value::Int(_) | Value::Float(_) => return None,
            };
            let start_1 =
                match eval_expr(&args[1], vars, arrays, user_functions, fn_stack, rng_state)? {
                    Value::Int(n) => n,
                    Value::Float(f) => f as i32,
                    Value::Str(_) => return None,
                };
            let len_wanted =
                match eval_expr(&args[2], vars, arrays, user_functions, fn_stack, rng_state)? {
                    Value::Int(n) => n,
                    Value::Float(f) => f as i32,
                    Value::Str(_) => return None,
                };
            if len_wanted <= 0 {
                return Some(Value::Str(String::new()));
            }

            let chars: Vec<char> = s.chars().collect();
            let len = chars.len();
            let start = if start_1 <= 1 {
                0
            } else {
                (start_1 - 1) as usize
            };
            if start >= len {
                return Some(Value::Str(String::new()));
            }
            let end = (start + len_wanted as usize).min(len);
            let out: String = chars[start..end].iter().collect();
            Some(Value::Str(out))
        }
        "TRIM$" => {
            if args.len() != 1 {
                return None;
            }
            let s = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Str(s) => s,
                Value::Int(_) | Value::Float(_) => return None,
            };
            Some(Value::Str(s.trim().to_string()))
        }
        "UCASE$" => {
            if args.len() != 1 {
                return None;
            }
            let s = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Str(s) => s,
                Value::Int(_) | Value::Float(_) => return None,
            };
            Some(Value::Str(s.to_ascii_uppercase()))
        }
        "LCASE$" => {
            if args.len() != 1 {
                return None;
            }
            let s = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Str(s) => s,
                Value::Int(_) | Value::Float(_) => return None,
            };
            Some(Value::Str(s.to_ascii_lowercase()))
        }
        "REPLACE$" => {
            if args.len() != 3 {
                return None;
            }
            let s = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Str(s) => s,
                Value::Int(_) | Value::Float(_) => return None,
            };
            let from = match eval_expr(&args[1], vars, arrays, user_functions, fn_stack, rng_state)?
            {
                Value::Str(s) => s,
                Value::Int(_) | Value::Float(_) => return None,
            };
            let to = match eval_expr(&args[2], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Str(s) => s,
                Value::Int(_) | Value::Float(_) => return None,
            };
            Some(Value::Str(s.replace(&from, &to)))
        }
        "VAL" => {
            if args.len() != 1 {
                return None;
            }
            let s = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Str(s) => s,
                Value::Int(_) | Value::Float(_) => return None,
            };
            let n = s.trim().parse::<i32>().unwrap_or(0);
            Some(Value::Int(n))
        }
        "STR$" => {
            if args.len() != 1 {
                return None;
            }
            let n = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Int(n) => n,
                Value::Float(f) => f as i32,
                Value::Str(_) => return None,
            };
            Some(Value::Str(n.to_string()))
        }
        "HEX$" => {
            if args.len() != 1 {
                return None;
            }
            let n = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Int(n) => n,
                Value::Float(f) => f as i32,
                Value::Str(_) => return None,
            };
            if n < 0 {
                Some(Value::Str(format!("-{:X}", (-n) as u32)))
            } else {
                Some(Value::Str(format!("{:X}", n as u32)))
            }
        }
        "BIN$" => {
            if args.len() != 1 {
                return None;
            }
            let n = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Int(n) => n,
                Value::Float(f) => f as i32,
                Value::Str(_) => return None,
            };
            if n < 0 {
                Some(Value::Str(format!("-{:b}", (-n) as u32)))
            } else {
                Some(Value::Str(format!("{:b}", n as u32)))
            }
        }
        "DEC" => {
            if args.len() != 1 {
                return None;
            }
            let s = match eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)? {
                Value::Str(s) => s.trim().to_string(),
                Value::Int(n) => return Some(Value::Int(n)),
                Value::Float(f) => return Some(Value::Int(f as i32)),
            };
            let sl = s.to_ascii_lowercase();
            let n = if let Some(rest) = sl.strip_prefix("0x") {
                i32::from_str_radix(rest, 16).ok().unwrap_or(0)
            } else if let Some(rest) = sl.strip_prefix("0b") {
                i32::from_str_radix(rest, 2).ok().unwrap_or(0)
            } else {
                s.parse::<i32>().ok().unwrap_or(0)
            };
            Some(Value::Int(n))
        }
        "INT" => {
            if args.len() != 1 {
                return None;
            }
            let v = eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)?;
            Some(Value::Int(to_f64(&v)?.floor() as i32))
        }
        "FRAC" => {
            if args.len() != 1 {
                return None;
            }
            let v = eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)?;
            let f = to_f64(&v)?;
            Some(Value::Float(f - f.floor()))
        }
        "ABS" => {
            if args.len() != 1 {
                return None;
            }
            let v = eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)?;
            match v {
                Value::Int(n) => Some(Value::Int(n.abs())),
                Value::Float(f) => Some(Value::Float(f.abs())),
                Value::Str(_) => None,
            }
        }
        "SGN" => {
            if args.len() != 1 {
                return None;
            }
            let x = to_f64(&eval_expr(
                &args[0],
                vars,
                arrays,
                user_functions,
                fn_stack,
                rng_state,
            )?)?;
            Some(Value::Int(if x > 0.0 {
                1
            } else if x < 0.0 {
                -1
            } else {
                0
            }))
        }
        "RND" => {
            if !args.is_empty() {
                return None;
            }
            // LCG constants from Numerical Recipes.
            *rng_state = rng_state.wrapping_mul(1664525).wrapping_add(1013904223);
            let x = ((*rng_state >> 8) as f64) / ((u32::MAX as u64) as f64);
            Some(Value::Float(x.fract()))
        }
        "SLEEP" => {
            if args.len() != 1 {
                return None;
            }
            let ms = to_f64(&eval_expr(
                &args[0],
                vars,
                arrays,
                user_functions,
                fn_stack,
                rng_state,
            )?)?;
            if !ms.is_finite() || ms < 0.0 {
                return None;
            }
            thread::sleep(Duration::from_millis(ms.trunc() as u64));
            Some(Value::Int(0))
        }
        "SIN" | "COS" | "TAN" | "ASIN" | "ACOS" | "ATAN" | "EXP" | "LOG" | "LN" | "SQRT" => {
            if args.len() != 1 {
                return None;
            }
            let v = eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)?;
            let x = to_f64(&v)?;
            let y = match name {
                "SIN" => x.sin(),
                "COS" => x.cos(),
                "TAN" => x.tan(),
                "ASIN" => x.asin(),
                "ACOS" => x.acos(),
                "ATAN" => x.atan(),
                "EXP" => x.exp(),
                "SQRT" => {
                    if x < 0.0 {
                        return None;
                    }
                    x.sqrt()
                }
                "LOG" => {
                    if x <= 0.0 {
                        return None;
                    }
                    x.log10()
                }
                "LN" => {
                    if x <= 0.0 {
                        return None;
                    }
                    x.ln()
                }
                _ => unreachable!(),
            };
            Some(Value::Float(y))
        }
        "INBUF" => {
            if !args.is_empty() {
                return None;
            }
            Some(Value::Int(stdin_buffer_len().unwrap_or(0)))
        }
        "GETBUF$" => {
            if !args.is_empty() {
                return None;
            }
            // Keep GETBUF$ non-blocking even in terminals where read behavior can vary.
            if stdin_buffer_len().unwrap_or(0) <= 0 {
                return Some(Value::Str(String::new()));
            }
            Some(Value::Str(read_one_from_input_buffer().unwrap_or_default()))
        }
        _ => {
            if let Some((arg_name, body)) = user_functions.get(name) {
                if args.len() != 1 {
                    return None;
                }
                if fn_stack.iter().any(|n| n == name) {
                    return None;
                }
                let arg_value =
                    eval_expr(&args[0], vars, arrays, user_functions, fn_stack, rng_state)?;
                let mut local_vars = vars.clone();
                local_vars.insert(arg_name.clone(), arg_value);
                fn_stack.push(name.to_string());
                let out = eval_expr(
                    body,
                    &local_vars,
                    arrays,
                    user_functions,
                    fn_stack,
                    rng_state,
                );
                fn_stack.pop();
                out
            } else {
                None
            }
        }
    }
}

fn compare_values(op: CompareOp, left: &Value, right: &Value) -> bool {
    match op {
        CompareOp::Eq => match (left, right) {
            (Value::Str(a), Value::Str(b)) => a == b,
            _ => match (to_f64(left), to_f64(right)) {
                (Some(a), Some(b)) => (a - b).abs() <= f64::EPSILON,
                _ => false,
            },
        },
        CompareOp::Gt => match (to_f64(left), to_f64(right)) {
            (Some(a), Some(b)) => a > b,
            _ => false,
        },
        CompareOp::Ge => match (to_f64(left), to_f64(right)) {
            (Some(a), Some(b)) => a >= b,
            _ => false,
        },
        CompareOp::Lt => match (to_f64(left), to_f64(right)) {
            (Some(a), Some(b)) => a < b,
            _ => false,
        },
        CompareOp::Le => match (to_f64(left), to_f64(right)) {
            (Some(a), Some(b)) => a <= b,
            _ => false,
        },
    }
}

fn runtime_error(
    stdout: &mut dyn Write,
    code: i32,
    name: &str,
    line_number: usize,
) -> io::Result<()> {
    writeln!(stdout, "?ERROR {} {} IN {}", code, name, line_number)
}

fn assign_input_value(state: &mut RuntimeState, var: &str, raw: &str, force_string: bool) {
    if force_string || var.ends_with('$') {
        state
            .vars
            .insert(var.to_string(), Value::Str(raw.to_string()));
    } else if let Ok(n) = raw.trim().parse::<i32>() {
        state.vars.insert(var.to_string(), Value::Int(n));
    } else if let Ok(f) = raw.trim().parse::<f64>() {
        state.vars.insert(var.to_string(), Value::Float(f));
    }
}

struct RuntimeState {
    vars: HashMap<String, Value>,
    arrays: HashMap<String, Vec<Value>>,
    data_pool: Vec<Value>,
    data_cursor: usize,
    user_functions: HashMap<String, (String, Expr)>,
    rng_state: u64,
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            vars: HashMap::new(),
            arrays: HashMap::new(),
            data_pool: Vec::new(),
            data_cursor: 0,
            user_functions: HashMap::new(),
            rng_state: 1,
        }
    }
}

#[derive(Debug, Clone)]
struct ForFrame {
    var: String,
    end: i32,
    step: i32,
    for_index: usize,
    next_index: usize,
}

fn find_matching_next(lines: &[ProgramLine], for_index: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, line) in lines.iter().enumerate().skip(for_index + 1) {
        match line.command {
            Command::For(_, _, _, _) => depth += 1,
            Command::Next(_) => {
                if depth == 0 {
                    return Some(idx);
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    None
}

fn execute_program_with_state(
    lines: &[ProgramLine],
    state: &mut RuntimeState,
    stdout: &mut dyn Write,
    input_reader: &mut dyn FnMut() -> io::Result<Option<String>>,
) -> io::Result<()> {
    let mut index = 0;
    let mut for_stack: Vec<ForFrame> = Vec::new();
    let mut gosub_stack: Vec<usize> = Vec::new();
    state.data_pool = lines
        .iter()
        .flat_map(|l| match &l.command {
            Command::Data(items) => items.clone(),
            _ => Vec::new(),
        })
        .collect();
    state.data_cursor = 0;
    let line_to_index: HashMap<usize, usize> = lines
        .iter()
        .enumerate()
        .map(|(idx, line)| (line.line_number, idx))
        .collect();

    while index < lines.len() {
        let mut fn_stack: Vec<String> = Vec::new();
        let current_line = lines[index].line_number;
        match &lines[index].command {
            Command::Print(expr, newline) => {
                if let Some(value) = eval_expr(
                    expr,
                    &state.vars,
                    &state.arrays,
                    &state.user_functions,
                    &mut fn_stack,
                    &mut state.rng_state,
                ) {
                    if *newline {
                        writeln!(stdout, "{}", value_to_string(&value))?;
                    } else {
                        write!(stdout, "{}", value_to_string(&value))?;
                        stdout.flush()?;
                    }
                }
                index += 1;
            }
            Command::PrintUsing(picture_expr, value_expr, newline) => {
                let picture = match eval_expr(
                    picture_expr,
                    &state.vars,
                    &state.arrays,
                    &state.user_functions,
                    &mut fn_stack,
                    &mut state.rng_state,
                ) {
                    Some(Value::Str(s)) => s,
                    _ => {
                        index += 1;
                        continue;
                    }
                };
                let number = match eval_expr(
                    value_expr,
                    &state.vars,
                    &state.arrays,
                    &state.user_functions,
                    &mut fn_stack,
                    &mut state.rng_state,
                ) {
                    Some(Value::Int(n)) => n as f64,
                    Some(Value::Float(f)) => f,
                    _ => {
                        index += 1;
                        continue;
                    }
                };
                if let Some(formatted) = format_integer_with_picture(number as i32, &picture) {
                    if *newline {
                        writeln!(stdout, "{}", formatted)?;
                    } else {
                        write!(stdout, "{}", formatted)?;
                        stdout.flush()?;
                    }
                }
                index += 1;
            }
            Command::Input(vars) => {
                if let Some(line) = input_reader()? {
                    if let Some(values) =
                        split_commas_respecting_quotes(line.trim_end_matches(['\r', '\n']))
                    {
                        for (idx, var) in vars.iter().enumerate() {
                            if let Some(raw) = values.get(idx) {
                                assign_input_value(state, var, raw, false);
                            }
                        }
                    }
                }
                index += 1;
            }
            Command::InputStr(vars) => {
                if let Some(line) = input_reader()? {
                    if let Some(values) =
                        split_commas_respecting_quotes(line.trim_end_matches(['\r', '\n']))
                    {
                        for (idx, var) in vars.iter().enumerate() {
                            if let Some(raw) = values.get(idx) {
                                assign_input_value(state, var, raw, true);
                            }
                        }
                    }
                }
                index += 1;
            }
            Command::Data(_) => {
                index += 1;
            }
            Command::Read(targets) => {
                let mut out_of_data = false;
                for target in targets {
                    if state.data_cursor >= state.data_pool.len() {
                        runtime_error(stdout, 13, "OUT OF DATA ERROR", current_line)?;
                        out_of_data = true;
                        break;
                    }
                    let value = state.data_pool[state.data_cursor].clone();
                    state.data_cursor += 1;
                    match target {
                        LValue::Var(name) => {
                            state.vars.insert(name.clone(), value);
                        }
                        LValue::ArrayElem(name, idx_expr) => {
                            if let Some(idx) = eval_expr(
                                idx_expr,
                                &state.vars,
                                &state.arrays,
                                &state.user_functions,
                                &mut fn_stack,
                                &mut state.rng_state,
                            )
                            .and_then(to_index_one_based)
                            {
                                if let Some(arr) = state.arrays.get_mut(name) {
                                    if idx <= arr.len() {
                                        arr[idx - 1] = value;
                                    }
                                }
                            }
                        }
                    }
                }
                if out_of_data {
                    // Keep execution moving like other recoverable runtime errors.
                }
                index += 1;
            }
            Command::Restore => {
                state.data_cursor = 0;
                index += 1;
            }
            Command::Seed(expr) => {
                if let Some(v) = eval_expr(
                    expr,
                    &state.vars,
                    &state.arrays,
                    &state.user_functions,
                    &mut fn_stack,
                    &mut state.rng_state,
                ) {
                    if let Some(n) = to_f64(&v) {
                        state.rng_state = (n as i64 as u64).wrapping_add(1);
                    }
                }
                index += 1;
            }
            Command::DefFn(name, arg, body) => {
                state
                    .user_functions
                    .insert(name.clone(), (arg.clone(), body.clone()));
                index += 1;
            }
            Command::Assign(target, expr) => {
                if let Some(value) = eval_expr(
                    expr,
                    &state.vars,
                    &state.arrays,
                    &state.user_functions,
                    &mut fn_stack,
                    &mut state.rng_state,
                ) {
                    match target {
                        LValue::Var(name) => {
                            state.vars.insert(name.clone(), value);
                        }
                        LValue::ArrayElem(name, idx_expr) => {
                            if let Some(idx) = eval_expr(
                                idx_expr,
                                &state.vars,
                                &state.arrays,
                                &state.user_functions,
                                &mut fn_stack,
                                &mut state.rng_state,
                            )
                            .and_then(to_index_one_based)
                            {
                                if let Some(arr) = state.arrays.get_mut(name) {
                                    if idx <= arr.len() {
                                        arr[idx - 1] = value;
                                    }
                                }
                            }
                        }
                    }
                }
                index += 1;
            }
            Command::Dim(name, size_expr) => {
                if let Some(Value::Int(size)) = eval_expr(
                    size_expr,
                    &state.vars,
                    &state.arrays,
                    &state.user_functions,
                    &mut fn_stack,
                    &mut state.rng_state,
                ) {
                    let len = if size > 0 { size as usize } else { 0 };
                    state
                        .arrays
                        .insert(name.clone(), vec![default_array_value(name); len]);
                }
                index += 1;
            }
            Command::For(var, start_expr, end_expr, step_expr) => {
                let start = match eval_expr(
                    start_expr,
                    &state.vars,
                    &state.arrays,
                    &state.user_functions,
                    &mut fn_stack,
                    &mut state.rng_state,
                ) {
                    Some(Value::Int(n)) => n,
                    Some(Value::Float(f)) => f as i32,
                    _ => {
                        index += 1;
                        continue;
                    }
                };
                let end = match eval_expr(
                    end_expr,
                    &state.vars,
                    &state.arrays,
                    &state.user_functions,
                    &mut fn_stack,
                    &mut state.rng_state,
                ) {
                    Some(Value::Int(n)) => n,
                    Some(Value::Float(f)) => f as i32,
                    _ => {
                        index += 1;
                        continue;
                    }
                };
                let step = match step_expr {
                    Some(expr) => match eval_expr(
                        expr,
                        &state.vars,
                        &state.arrays,
                        &state.user_functions,
                        &mut fn_stack,
                        &mut state.rng_state,
                    ) {
                        Some(Value::Int(n)) => n,
                        Some(Value::Float(f)) => f as i32,
                        _ => {
                            index += 1;
                            continue;
                        }
                    },
                    None => 1,
                };
                if step == 0 {
                    runtime_error(stdout, 10, "STEP ZERO ERROR", current_line)?;
                    if let Some(next_index) = find_matching_next(lines, index) {
                        index = next_index + 1;
                    } else {
                        index += 1;
                    }
                    continue;
                }
                let next_index = match find_matching_next(lines, index) {
                    Some(v) => v,
                    None => {
                        index += 1;
                        continue;
                    }
                };
                state.vars.insert(var.clone(), Value::Int(start));
                if (step > 0 && start > end) || (step < 0 && start < end) {
                    index = next_index + 1;
                    continue;
                }
                if let Some(top) = for_stack.last() {
                    if top.for_index == index {
                        for_stack.pop();
                    }
                }
                for_stack.push(ForFrame {
                    var: var.clone(),
                    end,
                    step,
                    for_index: index,
                    next_index,
                });
                index += 1;
            }
            Command::Next(var) => {
                if let Some(frame) = for_stack.last_mut() {
                    if frame.var == *var && frame.next_index == index {
                        let current = match state.vars.get(var) {
                            Some(Value::Int(n)) => *n,
                            _ => {
                                index += 1;
                                continue;
                            }
                        };
                        let next_value = current + frame.step;
                        state.vars.insert(var.clone(), Value::Int(next_value));
                        let continue_loop = if frame.step > 0 {
                            next_value <= frame.end
                        } else {
                            next_value >= frame.end
                        };
                        if continue_loop {
                            index = frame.for_index + 1;
                        } else {
                            for_stack.pop();
                            index += 1;
                        }
                    } else {
                        runtime_error(stdout, 11, "NEXT ERROR", current_line)?;
                        index += 1;
                    }
                } else {
                    runtime_error(stdout, 11, "NEXT ERROR", current_line)?;
                    index += 1;
                }
            }
            Command::Gosub(target_line) => {
                if let Some(&target_index) = line_to_index.get(target_line) {
                    gosub_stack.push(index + 1);
                    index = target_index;
                } else {
                    index += 1;
                }
            }
            Command::Return => {
                if let Some(ret_index) = gosub_stack.pop() {
                    index = ret_index;
                } else {
                    runtime_error(stdout, 12, "RETURN ERROR", current_line)?;
                    index += 1;
                }
            }
            Command::Rem => {
                index += 1;
            }
            Command::IfThen(left, op, right, then_line, else_line) => {
                let l = eval_expr(
                    left,
                    &state.vars,
                    &state.arrays,
                    &state.user_functions,
                    &mut fn_stack,
                    &mut state.rng_state,
                );
                let r = eval_expr(
                    right,
                    &state.vars,
                    &state.arrays,
                    &state.user_functions,
                    &mut fn_stack,
                    &mut state.rng_state,
                );
                let cond = match (l.as_ref(), r.as_ref()) {
                    (Some(lv), Some(rv)) => compare_values(*op, lv, rv),
                    _ => false,
                };
                if cond {
                    if let Some(&target_index) = line_to_index.get(then_line) {
                        index = target_index;
                    } else {
                        index += 1;
                    }
                } else if let Some(else_target) = else_line {
                    if let Some(&target_index) = line_to_index.get(else_target) {
                        index = target_index;
                    } else {
                        index += 1;
                    }
                } else {
                    index += 1;
                }
            }
            Command::Goto(target_line) => {
                if let Some(&target_index) = line_to_index.get(target_line) {
                    index = target_index;
                } else {
                    index += 1;
                }
            }
            Command::End => break,
        }
    }

    Ok(())
}

fn execute_program(lines: &[ProgramLine], stdout: &mut dyn Write) -> io::Result<()> {
    let mut state = RuntimeState::default();
    let mut no_input = || Ok(None);
    execute_program_with_state(lines, &mut state, stdout, &mut no_input)
}

fn repl_store_line(
    input: &str,
    line_map: &mut BTreeMap<usize, String>,
    stdout: &mut dyn Write,
) -> io::Result<bool> {
    let mut parts = input.splitn(2, char::is_whitespace);
    let first = match parts.next() {
        Some(p) => p,
        None => return Ok(false),
    };
    let line_number: usize = match first.parse() {
        Ok(n) => n,
        Err(_) => return Ok(false),
    };

    let command_src = parts.next().unwrap_or("").trim();
    if command_src.is_empty() {
        line_map.remove(&line_number);
        return Ok(true);
    }

    if parse_command(command_src).is_some() {
        line_map.insert(line_number, command_src.to_string());
    } else {
        writeln!(stdout, "?SYNTAX ERROR IN {}", line_number)?;
    }
    Ok(true)
}

fn list_program(
    program: &BTreeMap<usize, String>,
    list_arg: &str,
    stdout: &mut dyn Write,
) -> io::Result<bool> {
    let arg = list_arg.trim();
    let (start, end) = if arg.is_empty() {
        (None, None)
    } else if let Some((start_src, end_src)) = arg.split_once('-') {
        let start: usize = match start_src.trim().parse() {
            Ok(v) => v,
            Err(_) => return Ok(false),
        };
        let end: Option<usize> = if end_src.trim().is_empty() {
            None
        } else {
            match end_src.trim().parse() {
                Ok(v) => Some(v),
                Err(_) => return Ok(false),
            }
        };
        (Some(start), end)
    } else if let Ok(n) = arg.parse::<usize>() {
        (Some(n), Some(n))
    } else {
        return Ok(false);
    };

    for (line_number, command_src) in program {
        if let Some(s) = start {
            if *line_number < s {
                continue;
            }
        }
        if let Some(e) = end {
            if *line_number > e {
                continue;
            }
        }
        writeln!(
            stdout,
            "{} {}",
            line_number,
            command_src.to_ascii_uppercase()
        )?;
    }
    Ok(true)
}

fn set_terminal_noncanonical_nonblocking() {
    let _ = ProcessCommand::new("stty")
        .args(["-icanon", "min", "0", "time", "0"])
        .status();
}

fn restore_terminal_sane() {
    let _ = ProcessCommand::new("stty").arg("sane").status();
}

struct TerminalModeGuard {
    active: bool,
}

impl TerminalModeGuard {
    fn new_for_stdin_tty() -> Self {
        if io::stdin().is_terminal() {
            set_terminal_noncanonical_nonblocking();
            Self { active: true }
        } else {
            Self { active: false }
        }
    }
}

impl Drop for TerminalModeGuard {
    fn drop(&mut self) {
        if self.active {
            restore_terminal_sane();
        }
    }
}

fn stdin_buffer_len() -> Option<i32> {
    let stdin = io::stdin();
    let fd = stdin.as_raw_fd();
    let mut n: i32 = 0;
    // SAFETY: ioctl called with valid stdin fd and pointer to writable i32.
    let rc = unsafe { ioctl(fd, FIONREAD, &mut n as *mut i32) };
    if rc == 0 {
        Some(n.max(0))
    } else {
        None
    }
}

fn read_one_char_from_input_buffer() -> Option<char> {
    let stdin = io::stdin();
    let fd = stdin.as_raw_fd();

    // SAFETY: fcntl called with valid stdin fd.
    let old_flags = unsafe { fcntl(fd, F_GETFL) };
    if old_flags < 0 {
        return None;
    }

    // SAFETY: fcntl called with valid stdin fd and flag bitmask.
    let set_ok = unsafe { fcntl(fd, F_SETFL, old_flags | O_NONBLOCK) };
    if set_ok < 0 {
        return None;
    }

    let mut buf = [0u8; 1];
    // SAFETY: read called with valid stdin fd and writable 1-byte buffer.
    let n = unsafe { read(fd, buf.as_mut_ptr() as *mut c_void, 1) };
    let out = match n {
        1 => Some(buf[0] as char),
        _ => None,
    };

    // SAFETY: restore original fd flags.
    let _ = unsafe { fcntl(fd, F_SETFL, old_flags) };
    out
}

fn read_one_from_input_buffer() -> Option<String> {
    read_one_char_from_input_buffer().map(|c| c.to_string())
}

fn run_repl(stdout: &mut dyn Write) -> io::Result<()> {
    let stdin = io::stdin();
    let mut program: BTreeMap<usize, String> = BTreeMap::new();
    let mut state = RuntimeState::default();
    let mut input = String::new();
    let mut runtime_input = String::new();

    loop {
        write!(stdout, "READY> ")?;
        stdout.flush()?;

        input.clear();
        let bytes = stdin.read_line(&mut input)?;
        if bytes == 0 {
            continue;
        }
        let line = input.trim();
        if line.is_empty() {
            continue;
        }

        if repl_store_line(line, &mut program, stdout)? {
            continue;
        }

        match line {
            cmd if cmd.eq_ignore_ascii_case("RUN") => {
                let lines = parse_program_from_map(&program);
                let terminal_guard = TerminalModeGuard::new_for_stdin_tty();
                let noncanonical_mode = terminal_guard.active;
                let mut read_input = || -> io::Result<Option<String>> {
                    runtime_input.clear();
                    if noncanonical_mode {
                        loop {
                            if let Some(ch) = read_one_char_from_input_buffer() {
                                if ch == '\r' || ch == '\n' {
                                    break;
                                }
                                runtime_input.push(ch);
                            } else {
                                thread::sleep(Duration::from_millis(5));
                            }
                        }
                        Ok(Some(runtime_input.clone()))
                    } else {
                        let n = stdin.read_line(&mut runtime_input)?;
                        if n == 0 {
                            Ok(None)
                        } else {
                            Ok(Some(runtime_input.clone()))
                        }
                    }
                };
                execute_program_with_state(&lines, &mut state, stdout, &mut read_input)?;
                drop(terminal_guard);
            }
            cmd if strip_prefix_ci(cmd, "LIST").is_some() => {
                if !list_program(&program, strip_prefix_ci(cmd, "LIST").unwrap_or(""), stdout)? {
                    writeln!(stdout, "?SYNTAX ERROR")?;
                }
            }
            cmd if cmd.eq_ignore_ascii_case("NEW") => {
                program.clear();
            }
            cmd if cmd.eq_ignore_ascii_case("SYSTEM") => break,
            _ => {
                if let Some(command) = parse_command(line) {
                    let lines = vec![ProgramLine {
                        line_number: 10,
                        command,
                    }];
                    let mut no_input = || Ok(None);
                    execute_program_with_state(&lines, &mut state, stdout, &mut no_input)?;
                } else {
                    writeln!(stdout, "?SYNTAX ERROR")?;
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
fn run_repl_with_lines<I>(inputs: I, stdout: &mut dyn Write) -> io::Result<()>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    let mut program: BTreeMap<usize, String> = BTreeMap::new();
    let mut state = RuntimeState::default();
    let mut queue: std::collections::VecDeque<String> =
        inputs.into_iter().map(|s| s.as_ref().to_string()).collect();
    while let Some(raw) = queue.pop_front() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }

        if repl_store_line(line, &mut program, stdout)? {
            continue;
        }

        match line {
            cmd if cmd.eq_ignore_ascii_case("RUN") => {
                let lines = parse_program_from_map(&program);
                let mut read_input = || -> io::Result<Option<String>> {
                    Ok(queue.pop_front().map(|s| format!("{}\n", s)))
                };
                execute_program_with_state(&lines, &mut state, stdout, &mut read_input)?;
            }
            cmd if strip_prefix_ci(cmd, "LIST").is_some() => {
                if !list_program(&program, strip_prefix_ci(cmd, "LIST").unwrap_or(""), stdout)? {
                    writeln!(stdout, "?SYNTAX ERROR")?;
                }
            }
            cmd if cmd.eq_ignore_ascii_case("NEW") => {
                program.clear();
            }
            cmd if cmd.eq_ignore_ascii_case("SYSTEM") => break,
            _ => {
                if let Some(command) = parse_command(line) {
                    let lines = vec![ProgramLine {
                        line_number: 10,
                        command,
                    }];
                    let mut no_input = || Ok(None);
                    execute_program_with_state(&lines, &mut state, stdout, &mut no_input)?;
                } else {
                    writeln!(stdout, "?SYNTAX ERROR")?;
                }
            }
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    if stdin.is_terminal() {
        run_repl(&mut stdout)
    } else {
        let raw_lines: Vec<String> = stdin.lock().lines().filter_map(|line| line.ok()).collect();
        let lines = parse_program_from_strings(&raw_lines);
        execute_program(&lines, &mut stdout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str) -> String {
        let lines = parse_program_from_strings(src.lines());
        let mut out = Vec::new();
        execute_program(&lines, &mut out).expect("execution failed");
        String::from_utf8(out).expect("invalid utf8")
    }

    fn run_with_inputs(src: &str, inputs: &[&str]) -> String {
        let lines = parse_program_from_strings(src.lines());
        let mut out = Vec::new();
        let mut state = RuntimeState::default();
        let mut queue: std::collections::VecDeque<String> =
            inputs.iter().map(|s| format!("{}\n", s)).collect();
        let mut read_input = || -> io::Result<Option<String>> { Ok(queue.pop_front()) };
        execute_program_with_state(&lines, &mut state, &mut out, &mut read_input)
            .expect("execution failed");
        String::from_utf8(out).expect("invalid utf8")
    }

    #[test]
    fn assign_and_print_expression() {
        let out = run("10 A := 1 + 2 * 3\n20 PRINT A\n30 END\n");
        assert_eq!(out, "7\n");
    }

    #[test]
    fn goto_jumps_by_line_number() {
        let out = run("10 GOTO 30\n20 PRINT 1\n30 PRINT 2\n40 END\n");
        assert_eq!(out, "2\n");
    }

    #[test]
    fn if_then_else_works() {
        let out = run("10 A := 1\n20 IF A = 2 THEN 50 ELSE 40\n30 PRINT 30\n40 PRINT 40\n50 END\n");
        assert_eq!(out, "40\n");
    }

    #[test]
    fn if_comparison_operators_work() {
        let out = run(
            "10 A := 5\n20 IF A > 3 THEN 40 ELSE 30\n30 PRINT 30\n40 PRINT 40\n50 IF A >= 5 THEN 70 ELSE 60\n60 PRINT 60\n70 PRINT 70\n80 IF A < 6 THEN 100 ELSE 90\n90 PRINT 90\n100 PRINT 100\n110 IF A <= 5 THEN 130 ELSE 120\n120 PRINT 120\n130 PRINT 130\n140 END\n",
        );
        assert_eq!(out, "40\n70\n100\n130\n");
    }

    #[test]
    fn string_literals_with_escape_work() {
        let out = run("10 PRINT \"A\\nB\"\n20 PRINT 'C\\'D'\n30 END\n");
        assert_eq!(out, "A\nB\nC'D\n");
    }

    #[test]
    fn asc_and_chr_work() {
        let out = run("10 C := ASC(\"A\")\n20 PRINT C\n30 PRINT CHR$(66)\n40 END\n");
        assert_eq!(out, "65\nB\n");
    }

    #[test]
    fn left_mid_right_work_with_one_based_mid() {
        let out = run(
            "10 S := \"abcdef\"\n20 PRINT LEFT$(S, 2)\n30 PRINT MID$(S, 2, 3)\n40 PRINT RIGHT$(S, 2)\n50 END\n",
        );
        assert_eq!(out, "ab\nbcd\nef\n");
    }

    #[test]
    fn len_instr_trim_val_str_work() {
        let out = run(
            "10 PRINT LEN(\"abc\")\n20 PRINT INSTR(\"abcdef\", \"cd\")\n30 PRINT INSTR(\"abcdef\", \"zz\")\n40 PRINT TRIM$(\"  x y  \")\n50 PRINT VAL(\" 123 \")\n60 PRINT VAL(\"x\")\n70 PRINT STR$(42)\n80 END\n",
        );
        assert_eq!(out, "3\n3\n0\nx y\n123\n0\n42\n");
    }

    #[test]
    fn data_read_restore_work() {
        let out = run(
            "10 DATA 10, \"AB\", 30\n20 READ A, S$, B\n30 PRINT A\n40 PRINT S$\n50 PRINT B\n60 RESTORE\n70 READ C\n80 PRINT C\n90 END\n",
        );
        assert_eq!(out, "10\nAB\n30\n10\n");
    }

    #[test]
    fn read_out_of_data_reports_error_with_line() {
        let out = run("10 DATA 1\n20 READ A\n30 READ B\n40 END\n");
        assert_eq!(out, "?ERROR 13 OUT OF DATA ERROR IN 30\n");
    }

    #[test]
    fn array_dim_assign_and_read_work() {
        let out = run("10 DIM A(3)\n20 A(1) := 10\n30 A(2) := A(1) + 5\n40 PRINT A(2)\n50 END\n");
        assert_eq!(out, "15\n");
    }

    #[test]
    fn string_array_works() {
        let out = run("10 DIM S$(2)\n20 S$(1) := \"hi\"\n30 PRINT S$(1)\n40 END\n");
        assert_eq!(out, "hi\n");
    }

    #[test]
    fn print_using_with_picture_works() {
        let out = run(
            "10 A := 42\n20 PRINT USING \"0000\"; A\n30 PRINT USING \"####\"; A\n40 PRINT USING \"000\"; -7\n50 END\n",
        );
        assert_eq!(out, "0042\n  42\n-007\n");
    }

    #[test]
    fn print_without_newline_works() {
        let out = run("10 PRINT \"A\";\n20 PRINT \"B\"\n30 END\n");
        assert_eq!(out, "AB\n");
    }

    #[test]
    fn rem_and_apostrophe_comment_work() {
        let out = run("10 REM this is ignored\n20 ' also ignored\n30 PRINT 1\n40 END\n");
        assert_eq!(out, "1\n");
    }

    #[test]
    fn gosub_and_return_work() {
        let out = run("10 A := 1\n20 GOSUB 100\n30 PRINT A\n40 END\n100 A := A + 2\n110 RETURN\n");
        assert_eq!(out, "3\n");
    }

    #[test]
    fn input_and_input_str_work() {
        let out = run_with_inputs(
            "10 PRINT \"N? \";\n20 INPUT N\n30 PRINT \"S? \";\n40 INPUT$ S$\n50 PRINT N\n60 PRINT S$\n70 END\n",
            &["42", "hello"],
        );
        assert_eq!(out, "N? S? 42\nhello\n");
    }

    #[test]
    fn input_with_multiple_variables_works() {
        let out = run_with_inputs(
            "10 INPUT A, B, S$\n20 PRINT A\n30 PRINT B\n40 PRINT S$\n50 END\n",
            &["1, 2, hello"],
        );
        assert_eq!(out, "1\n2\nhello\n");
    }

    #[test]
    fn def_fn_works_with_argument_local_and_globals() {
        let out =
            run("10 A := 10\n20 DEF FNX(T) = T * T + A\n30 PRINT FNX(3)\n40 PRINT A\n50 END\n");
        assert_eq!(out, "19\n10\n");
    }

    #[test]
    fn math_functions_work() {
        let out = run(
            "10 PRINT INT(3.9)\n20 PRINT FRAC(3.9)\n30 PRINT STR$(INT(SIN(0)))\n40 PRINT INT(EXP(1))\n50 PRINT INT(LOG(100))\n60 PRINT INT(LN(EXP(1)))\n70 END\n",
        );
        assert_eq!(out, "3\n0.9\n0\n2\n2\n1\n");
    }

    #[test]
    fn extra_math_functions_work() {
        let out = run(
            "10 PRINT ABS(-3)\n20 PRINT ABS(-3.5)\n30 PRINT SGN(-2)\n40 PRINT SGN(0)\n50 PRINT SGN(7)\n60 PRINT SQRT(9)\n70 END\n",
        );
        assert_eq!(out, "3\n3.5\n-1\n0\n1\n3.0\n");
    }

    #[test]
    fn random_and_conversion_functions_work() {
        let out = run(
            "10 SEED 123\n20 A := RND()\n30 SEED 123\n40 B := RND()\n50 IF A = B THEN 70 ELSE 60\n60 PRINT \"NG\"\n70 PRINT UCASE$(\"abC\")\n80 PRINT LCASE$(\"AbC\")\n90 PRINT REPLACE$(\"abcabc\", \"ab\", \"X\")\n100 PRINT HEX$(255)\n110 PRINT BIN$(5)\n120 PRINT DEC(\"0x10\")\n130 PRINT DEC(\"0b101\")\n140 END\n",
        );
        assert_eq!(out, "ABC\nabc\nXcXc\nFF\n101\n16\n5\n");
    }

    #[test]
    fn sleep_function_works() {
        let out = run("10 PRINT SLEEP(0)\n20 END\n");
        assert_eq!(out, "0\n");
    }

    #[test]
    fn inbuf_and_getbuf_functions_work_without_input() {
        let out = run(
            "10 IF INBUF() = 0 THEN 30 ELSE 20\n20 PRINT \"NG\"\n25 END\n30 IF GETBUF$() = \"\" THEN 40 ELSE 35\n35 PRINT \"NG2\"\n40 PRINT \"OK\"\n50 END\n",
        );
        assert_eq!(out, "OK\n");
    }

    #[test]
    fn for_next_works() {
        let out =
            run("10 S := 0\n20 FOR I := 1 TO 3\n30 S := S + I\n40 NEXT I\n50 PRINT S\n60 END\n");
        assert_eq!(out, "6\n");
    }

    #[test]
    fn for_with_step_works() {
        let out = run(
            "10 S := 0\n20 FOR I := 1 TO 5 STEP 2\n30 S := S + I\n40 NEXT I\n50 PRINT S\n60 END\n",
        );
        assert_eq!(out, "9\n");
    }

    #[test]
    fn for_with_negative_step_works() {
        let out = run(
            "10 S := 0\n20 FOR I := 5 TO 1 STEP -2\n30 S := S + I\n40 NEXT I\n50 PRINT S\n60 END\n",
        );
        assert_eq!(out, "9\n");
    }

    #[test]
    fn nested_for_next_works_without_fixed_limit() {
        let out = run(
            "10 C := 0\n20 FOR I := 1 TO 2\n30 FOR J := 1 TO 2\n40 C := C + 1\n50 NEXT J\n60 NEXT I\n70 PRINT C\n80 END\n",
        );
        assert_eq!(out, "4\n");
    }

    #[test]
    fn for_is_skipped_when_start_greater_than_end() {
        let out = run("10 X := 1\n20 FOR I := 5 TO 3\n30 X := 9\n40 NEXT I\n50 PRINT X\n60 END\n");
        assert_eq!(out, "1\n");
    }

    #[test]
    fn for_step_zero_is_error() {
        let out = run("10 FOR I := 1 TO 3 STEP 0\n20 PRINT 20\n30 NEXT I\n40 END\n");
        assert_eq!(out, "?ERROR 10 STEP ZERO ERROR IN 10\n");
    }

    #[test]
    fn repl_commands_run_list_new_and_system_work() {
        let input = vec![
            "10 a := 5",
            "20 print a",
            "list",
            "run",
            "print a",
            "new",
            "run",
            "system",
            "10 PRINT 999",
            "RUN",
        ];
        let mut out = Vec::new();
        run_repl_with_lines(input, &mut out).expect("repl failed");
        let s = String::from_utf8(out).expect("invalid utf8");
        assert_eq!(s, "10 A := 5\n20 PRINT A\n5\n5\n");
    }

    #[test]
    fn repl_list_with_ranges_works() {
        let input = vec![
            "10 a := 1",
            "20 print a",
            "30 end",
            "list 20",
            "list 15-25",
            "list 20-",
            "system",
        ];
        let mut out = Vec::new();
        run_repl_with_lines(input, &mut out).expect("repl failed");
        let s = String::from_utf8(out).expect("invalid utf8");
        assert_eq!(s, "20 PRINT A\n20 PRINT A\n20 PRINT A\n30 END\n");
    }
}
