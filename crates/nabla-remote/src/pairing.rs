//! One live offer per host. Claim under a lock before asking the human; a second device cannot race approval.
use crate::store::random;
use iroh::EndpointId;
use std::{
    io,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use url::Url;

pub const TTL: Duration = Duration::from_secs(300);
#[derive(Default)]
pub(crate) struct Gate {
    token: Option<String>,
    expires: Option<Instant>,
    failures: u8,
    claimant: Option<EndpointId>,
}
impl Gate {
    pub fn issue(&mut self, now: Instant) -> io::Result<String> {
        let token = format!("{:032x}", u128::from_le_bytes(random()?));
        *self = Self {
            token: Some(token.clone()),
            expires: Some(now + TTL),
            ..Self::default()
        };
        Ok(token)
    }
    pub fn claim(&mut self, token: &str, id: EndpointId, now: Instant) -> io::Result<Duration> {
        let left = self
            .expires
            .and_then(|t| t.checked_duration_since(now))
            .unwrap_or_default();
        if self.failures >= 5
            || left.is_zero()
            || !self
                .token
                .as_ref()
                .is_some_and(|s| bool::from(s.as_bytes().ct_eq(token.as_bytes())))
        {
            self.failures = self.failures.saturating_add(1);
            return Err(io::Error::other("invalid or expired pairing offer"));
        }
        self.token = None;
        self.claimant = Some(id);
        Ok(left)
    }
    pub fn pending(&self, id: EndpointId, now: Instant) -> bool {
        self.claimant == Some(id) && self.expires.is_some_and(|end| now < end)
    }
}

pub(crate) fn code(id: EndpointId, token: &str, name: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("node", &id.to_string())
        .append_pair("token", token)
        .append_pair("name", name)
        .finish();
    format!("nabla-pair://v1?{query}")
}

pub(crate) fn parse(text: &str) -> Option<(EndpointId, String)> {
    if text.len() > 1024 || !text.starts_with("nabla-pair://v1?") {
        return None;
    }
    let url = Url::parse(text).ok()?;
    let (mut id, mut token, mut name) = (None, None, None);
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "node" if id.is_none() => id = Some(v.parse().ok()?),
            "token"
                if token.is_none() && v.len() == 32 && v.bytes().all(|c| c.is_ascii_hexdigit()) =>
            {
                token = Some(v.into_owned())
            }
            "name" if name.is_none() => name = Some(v.into_owned()),
            _ => return None,
        }
    }
    Some((id?, token?))
}
