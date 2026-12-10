//! Formatting helpers that reproduce what the Python scripts print.
use std::io::{self, Write};

/// Print a message to stderr and exit with status 1, like Python's `sys.exit(msg)`.
pub fn die(msg: &str) -> ! {
    let _ = io::stdout().flush();
    eprintln!("{msg}");
    std::process::exit(1);
}

/// Die quietly when the reader of a pipe goes away (e.g. `| head`), like most Unix tools.
pub fn reset_sigpipe() {
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

fn group_into(digits: &str, out: &mut String) {
    let len = digits.len();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
}

/// Python's `f"{n:,}"`.
pub fn commas(n: i128) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut s = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if n < 0 {
        s.push('-');
    }
    group_into(&digits, &mut s);
    s
}

/// Python's `f"{x:,.{prec}f}"`.
pub fn commas_f(x: f64, prec: usize) -> String {
    let text = format!("{x:.prec$}");
    let (sign, rest) = match text.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", text.as_str()),
    };
    let (int, frac) = match rest.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (rest, None),
    };
    let mut s = sign.to_string();
    group_into(int, &mut s);
    if let Some(f) = frac {
        s.push('.');
        s.push_str(f);
    }
    s
}

/// Python's `str(float)`, so values stored in the database meta table match exactly.
pub fn py_float(x: f64) -> String {
    if x.is_finite() && x.fract() == 0.0 && x.abs() < 1e16 {
        format!("{x:.1}")
    } else {
        format!("{x}")
    }
}

pub fn gib(bytes: u64) -> f64 {
    bytes as f64 / (1u64 << 30) as f64
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(DIGITS[(b >> 4) as usize] as char);
        s.push(DIGITS[(b & 15) as usize] as char);
    }
    s
}

/// One CSV row the way Python's csv module writes it (minimal quoting, CRLF).
pub fn csv_row<W: Write + ?Sized>(w: &mut W, fields: &[&str]) -> io::Result<()> {
    for (i, f) in fields.iter().enumerate() {
        if i > 0 {
            w.write_all(b",")?;
        }
        if f.bytes().any(|b| matches!(b, b',' | b'"' | b'\r' | b'\n')) {
            w.write_all(b"\"")?;
            w.write_all(f.replace('"', "\"\"").as_bytes())?;
            w.write_all(b"\"")?;
        } else {
            w.write_all(f.as_bytes())?;
        }
    }
    w.write_all(b"\r\n")
}

/// A JSON string as Python's `json.dumps(..., ensure_ascii=False)` writes it.
pub fn json_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}
