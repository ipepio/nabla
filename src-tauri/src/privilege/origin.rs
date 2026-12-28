//! Per-process MCP attribution. A numeric drawer label is not sufficient to
//! originate an approval. A supervised child also needs its own live tag.
//! No tag goes in a URL, a tool argument, a chat event or the persisted config.

/// The numeric prefix continues to route ordinary MCP calls. Without entropy
/// ordinary tools can still run, but admin calls fail closed.
pub(crate) fn issue(key: &str) -> String {
    let mut random = [0; 16];
    if key.parse::<i64>().is_err() || getrandom::fill(&mut random).is_err() {
        return key.to_owned();
    }
    format!("{key}_{:032x}", u128::from_le_bytes(random))
}

#[derive(Clone, Copy)]
pub(crate) struct Origin<'a> {
    pub session: i64,
    pub header: &'a str,
}

pub(crate) fn parse(value: Option<&str>) -> Result<Origin<'_>, String> {
    const DENIED: &str = "Administrator approval requires an attributed live chat.";
    let header = value.ok_or(DENIED)?;
    let (key, tag) = header.split_once('_').ok_or(DENIED)?;
    let session = key.parse::<i64>().map_err(|_| DENIED)?;
    if session <= 0
        || key != session.to_string()
        || tag.len() != 32
        || !tag.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err(DENIED.into());
    }
    Ok(Origin { session, header })
}

pub(crate) fn label(header: &str) -> &str {
    if parse(Some(header)).is_ok() {
        header.split_once('_').map_or(header, |(key, _)| key)
    } else {
        header
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chat_tags_rotate_per_launch_and_legacy_labels_only_route_ordinary_tools() {
        let first = issue("7");
        assert_eq!(parse(Some(&first)).unwrap().session, 7);
        assert_ne!(first, issue("7"));
        assert_eq!(label(&first), "7");
        for raw in [
            "42",
            "cli",
            "a-b_1",
            "1_bad",
            "0_0123456789abcdef0123456789abcdef",
        ] {
            assert_eq!(label(raw), raw);
            assert!(parse(Some(raw)).is_err());
        }
        assert!(parse(None).is_err());
    }
}
