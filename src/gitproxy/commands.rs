//! The ref-update commands at the start of a push:
//! `<old> <new> <ref>[\0capabilities]`, one per pkt-line, ended by a flush.

use bytes::Bytes;

use crate::scope::grant::RefDenied;
use crate::scope::Grant;
use crate::util::is_oid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub old: String,
    pub new: String,
    pub refname: String,
}

#[derive(Debug, Default)]
pub struct CommandList {
    pub commands: Vec<Command>,
    /// Capabilities the client asked for, from the first command.
    pub capabilities: Vec<String>,
}

impl CommandList {
    pub fn wants(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum LineError {
    /// Signed pushes carry the commands inside a certificate we do not parse.
    PushCert,
    Malformed,
}

/// Feed one data packet of the command section.
pub fn parse_line(list: &mut CommandList, payload: &Bytes) -> Result<(), LineError> {
    let (line, caps) = match payload.iter().position(|b| *b == 0) {
        Some(nul) => (&payload[..nul], Some(&payload[nul + 1..])),
        None => (&payload[..], None),
    };
    let line = std::str::from_utf8(line).map_err(|_| LineError::Malformed)?;
    let line = line.strip_suffix('\n').unwrap_or(line);
    if line.starts_with("push-cert") {
        return Err(LineError::PushCert);
    }
    if line.starts_with("shallow ") {
        return Ok(());
    }
    let mut parts = line.splitn(3, ' ');
    let (Some(old), Some(new), Some(refname)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(LineError::Malformed);
    };
    if !is_oid(old) || !is_oid(new) || old.len() != new.len() || refname.is_empty() {
        return Err(LineError::Malformed);
    }
    if let Some(caps) = caps {
        if list.commands.is_empty() {
            let caps = String::from_utf8_lossy(caps);
            list.capabilities = caps.split_ascii_whitespace().map(str::to_string).collect();
        }
    }
    list.commands.push(Command { old: old.into(), new: new.into(), refname: refname.into() });
    Ok(())
}

/// Check every command. Returns the refusals, empty when the push may go on.
pub fn check(grant: &Grant, list: &CommandList) -> Vec<(String, RefDenied)> {
    list.commands
        .iter()
        .filter_map(|c| grant.check_push_ref(&c.refname).err().map(|why| (c.refname.clone(), why)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oid(c: char) -> String {
        c.to_string().repeat(40)
    }

    #[test]
    fn first_line_carries_capabilities() {
        let mut list = CommandList::default();
        let first = format!("{} {} refs/heads/a\0 report-status side-band-64k agent=git/2\n", oid('0'), oid('a'));
        parse_line(&mut list, &Bytes::from(first)).unwrap();
        let second = format!("{} {} refs/heads/b\n", oid('a'), oid('b'));
        parse_line(&mut list, &Bytes::from(second)).unwrap();
        assert_eq!(list.commands.len(), 2);
        assert!(list.wants("side-band-64k") && !list.wants("atomic"));
        assert_eq!(list.commands[1].refname, "refs/heads/b");
    }

    #[test]
    fn ref_names_keep_spaces_out_of_the_oid_fields() {
        let mut list = CommandList::default();
        let line = format!("{} {} refs/heads/with space\n", oid('0'), oid('a'));
        parse_line(&mut list, &Bytes::from(line)).unwrap();
        assert_eq!(list.commands[0].refname, "refs/heads/with space");
    }

    #[test]
    fn bad_lines() {
        let mut list = CommandList::default();
        assert_eq!(parse_line(&mut list, &Bytes::from_static(b"push-cert\0caps\n")), Err(LineError::PushCert));
        assert_eq!(parse_line(&mut list, &Bytes::from_static(b"nonsense\n")), Err(LineError::Malformed));
        let mixed = format!("{} {} refs/heads/a\n", oid('0'), "a".repeat(64));
        assert_eq!(parse_line(&mut list, &Bytes::from(mixed)), Err(LineError::Malformed));
        assert!(parse_line(&mut list, &Bytes::from(format!("shallow {}\n", oid('a')))).is_ok());
        assert!(list.commands.is_empty());
    }
}
