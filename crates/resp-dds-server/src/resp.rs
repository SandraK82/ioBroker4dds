//! RESP2-Codec: Parsen eingehender Client-Kommandos und Kodieren von Antworten.
//! Dep-frei und synchron, damit die Protokoll-Schicht schnell testbar bleibt.

/// Ein RESP-Antwortwert.
#[derive(Debug, Clone, PartialEq)]
pub enum RespValue {
    Simple(String),
    Error(String),
    Int(i64),
    Bulk(Vec<u8>),
    /// Null-Bulk `$-1\r\n`
    Null,
    Array(Vec<RespValue>),
    /// Null-Array `*-1\r\n`
    NullArray,
}

impl RespValue {
    pub fn ok() -> Self {
        RespValue::Simple("OK".into())
    }
    pub fn bulk(s: impl Into<Vec<u8>>) -> Self {
        RespValue::Bulk(s.into())
    }

    /// Serialisiert den Wert ins RESP2-Wire-Format.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode_into(&mut out);
        out
    }

    fn encode_into(&self, out: &mut Vec<u8>) {
        match self {
            RespValue::Simple(s) => {
                out.push(b'+');
                out.extend_from_slice(s.as_bytes());
                out.extend_from_slice(b"\r\n");
            }
            RespValue::Error(s) => {
                out.push(b'-');
                out.extend_from_slice(s.as_bytes());
                out.extend_from_slice(b"\r\n");
            }
            RespValue::Int(n) => {
                out.push(b':');
                out.extend_from_slice(n.to_string().as_bytes());
                out.extend_from_slice(b"\r\n");
            }
            RespValue::Bulk(b) => {
                out.push(b'$');
                out.extend_from_slice(b.len().to_string().as_bytes());
                out.extend_from_slice(b"\r\n");
                out.extend_from_slice(b);
                out.extend_from_slice(b"\r\n");
            }
            RespValue::Null => out.extend_from_slice(b"$-1\r\n"),
            RespValue::NullArray => out.extend_from_slice(b"*-1\r\n"),
            RespValue::Array(items) => {
                out.push(b'*');
                out.extend_from_slice(items.len().to_string().as_bytes());
                out.extend_from_slice(b"\r\n");
                for item in items {
                    item.encode_into(out);
                }
            }
        }
    }
}

/// Ein geparstes Kommando: Argumente als rohe Byte-Vektoren (arg[0] = Kommandoname).
pub type Command = Vec<Vec<u8>>;

#[derive(Debug, PartialEq)]
pub enum ParseError {
    Protocol(String),
}

/// Versucht, EIN vollstaendiges Kommando am Anfang von `buf` zu parsen.
///
/// Rueckgabe:
/// - `Ok(Some((cmd, consumed)))` — vollstaendiges Kommando + Anzahl verbrauchter Bytes
/// - `Ok(None)` — Puffer enthaelt (noch) kein vollstaendiges Kommando (mehr Daten noetig)
/// - `Err(_)` — Protokollfehler
///
/// Unterstuetzt RESP-Arrays (so senden ioredis/Controller) sowie einfache
/// Inline-Kommandos (eine Zeile, durch Spaces getrennt — fuer redis-cli/Debug).
pub fn parse_command(buf: &[u8]) -> Result<Option<(Command, usize)>, ParseError> {
    if buf.is_empty() {
        return Ok(None);
    }
    if buf[0] == b'*' {
        parse_array_command(buf)
    } else {
        parse_inline_command(buf)
    }
}

fn find_crlf(buf: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    while i + 1 < buf.len() {
        if buf[i] == b'\r' && buf[i + 1] == b'\n' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn parse_array_command(buf: &[u8]) -> Result<Option<(Command, usize)>, ParseError> {
    // *<count>\r\n  dann count x  $<len>\r\n<bytes>\r\n
    let header_end = match find_crlf(buf, 1) {
        Some(p) => p,
        None => return Ok(None),
    };
    let count: i64 = std::str::from_utf8(&buf[1..header_end])
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ParseError::Protocol("ungueltige Array-Laenge".into()))?;
    if count < 0 {
        return Ok(Some((Vec::new(), header_end + 2)));
    }
    let mut pos = header_end + 2;
    let mut args: Command = Vec::with_capacity(count as usize);
    for _ in 0..count {
        if pos >= buf.len() {
            return Ok(None);
        }
        if buf[pos] != b'$' {
            return Err(ParseError::Protocol("Bulk-String erwartet".into()));
        }
        let len_end = match find_crlf(buf, pos + 1) {
            Some(p) => p,
            None => return Ok(None),
        };
        let len: i64 = std::str::from_utf8(&buf[pos + 1..len_end])
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| ParseError::Protocol("ungueltige Bulk-Laenge".into()))?;
        if len < 0 {
            args.push(Vec::new());
            pos = len_end + 2;
            continue;
        }
        let data_start = len_end + 2;
        let data_end = data_start + len as usize;
        if data_end + 2 > buf.len() {
            return Ok(None);
        }
        args.push(buf[data_start..data_end].to_vec());
        pos = data_end + 2; // ueberspringe abschliessendes \r\n
    }
    Ok(Some((args, pos)))
}

fn parse_inline_command(buf: &[u8]) -> Result<Option<(Command, usize)>, ParseError> {
    let line_end = match find_crlf(buf, 0) {
        Some(p) => p,
        None => return Ok(None),
    };
    let line = &buf[..line_end];
    let args: Command = line
        .split(|&b| b == b' ')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_vec())
        .collect();
    Ok(Some((args, line_end + 2)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_simple_bulk_int_null_array() {
        assert_eq!(RespValue::ok().encode(), b"+OK\r\n");
        assert_eq!(RespValue::bulk("hi").encode(), b"$2\r\nhi\r\n");
        assert_eq!(RespValue::Int(42).encode(), b":42\r\n");
        assert_eq!(RespValue::Null.encode(), b"$-1\r\n");
        assert_eq!(RespValue::Error("ERR x".into()).encode(), b"-ERR x\r\n");
        let arr = RespValue::Array(vec![RespValue::bulk("a"), RespValue::Null]);
        assert_eq!(arr.encode(), b"*2\r\n$1\r\na\r\n$-1\r\n");
    }

    #[test]
    fn parse_array_set_command() {
        let buf = b"*3\r\n$3\r\nSET\r\n$3\r\nfoo\r\n$3\r\nbar\r\n";
        let (cmd, n) = parse_command(buf).unwrap().unwrap();
        assert_eq!(n, buf.len());
        assert_eq!(cmd, vec![b"SET".to_vec(), b"foo".to_vec(), b"bar".to_vec()]);
    }

    #[test]
    fn parse_incomplete_returns_none() {
        // Header sagt 3 Argumente, aber nur eines geliefert.
        let buf = b"*3\r\n$3\r\nSET\r\n";
        assert_eq!(parse_command(buf).unwrap(), None);
    }

    #[test]
    fn parse_partial_bulk_payload_returns_none() {
        let buf = b"*1\r\n$5\r\nab"; // 5 Bytes versprochen, 2 da
        assert_eq!(parse_command(buf).unwrap(), None);
    }

    #[test]
    fn parse_two_commands_in_buffer() {
        let buf = b"*1\r\n$4\r\nPING\r\n*1\r\n$4\r\nQUIT\r\n";
        let (cmd1, n1) = parse_command(buf).unwrap().unwrap();
        assert_eq!(cmd1, vec![b"PING".to_vec()]);
        let (cmd2, n2) = parse_command(&buf[n1..]).unwrap().unwrap();
        assert_eq!(cmd2, vec![b"QUIT".to_vec()]);
        assert_eq!(n1 + n2, buf.len());
    }

    #[test]
    fn parse_inline_command() {
        let buf = b"PING\r\n";
        let (cmd, n) = parse_command(buf).unwrap().unwrap();
        assert_eq!(cmd, vec![b"PING".to_vec()]);
        assert_eq!(n, buf.len());
    }

    #[test]
    fn parse_binary_safe_payload() {
        // Bulk darf beliebige Bytes inkl. \r\n enthalten.
        let buf = b"*2\r\n$3\r\nSET\r\n$3\r\n\r\n\x00\r\n";
        let (cmd, _) = parse_command(buf).unwrap().unwrap();
        assert_eq!(cmd[1], vec![b'\r', b'\n', 0u8]);
    }
}
