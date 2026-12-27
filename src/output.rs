//! Adapted for JayNet Browser from H5i v0.5.7 (Apache-2.0). See NOTICE.
const MAX_STRING: usize = 256 * 1024;

pub fn scrub_text(text: &str) -> String {
    clean(text).0
}
pub fn clean(text: &str) -> (String, bool) {
    let text = Secrets::from_env().redact(text);
    let mut out = String::with_capacity(text.len().min(MAX_STRING));
    let mut budget = MAX_STRING;
    let mut dropped = 0usize;
    for (pos, ch) in text.char_indices() {
        let keep = match ch {
            '\t' | '\n' => Some(ch),
            // Carriage return is line-overwrite. Newline carries the meaning.
            '\r' => None,
            // C0, DEL, and the C1 block, which some terminals decode as escapes
            // in their own right.
            c if (c as u32) < 0x20 || (c as u32) == 0x7f => None,
            c if ((c as u32) >= 0x80 && (c as u32) <= 0x9f) => None,
            // Not controls, and they reorder the text around them, so a page
            // can render a URL as a host it is not.
            c if is_bidi_control(c) => None,
            c => Some(c),
        };
        let Some(ch) = keep else {
            dropped += 1;
            continue;
        };
        let len = ch.len_utf8();
        if len > budget {
            let rest = text.len().saturating_sub(pos);
            out.push_str(&format!("…[{rest} more bytes not relayed]"));
            return (out, true);
        }
        budget -= len;
        out.push(ch);
    }
    if dropped > 0 {
        out.push_str(&format!(" [{dropped} control characters removed]"));
    }
    (out, false)
}
pub fn is_bidi_control(c: char) -> bool {
    matches!(c,
        '\u{061C}' | '\u{200E}' | '\u{200F}'          // LRM, RLM
        | '\u{202A}'..='\u{202E}'        // LRE, RLE, PDF, LRO, RLO
        | '\u{2066}'..='\u{2069}'        // LRI, RLI, FSI, PDI
    )
}
pub struct Secrets(Vec<(String, String)>);
impl Secrets {
    pub fn from_env() -> Self {
        Self::from_pairs(
            std::env::vars_os().filter_map(|(key, value)| {
                Some((key.into_string().ok()?, value.into_string().ok()?))
            }),
        )
    }
    fn from_pairs(pairs: impl Iterator<Item = (String, String)>) -> Self {
        let mut pairs: Vec<_> = pairs
            .filter(|(key, value)| {
                (key.starts_with("H5I_SECRET_") || key.starts_with("JAYNET_BROWSER_SECRET_"))
                    && value.len() >= 4
            })
            .collect();
        pairs.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
        Self(pairs)
    }
    pub fn redact(&self, text: &str) -> String {
        if self.0.is_empty() {
            return text.to_owned();
        }
        let mut out = String::new();
        let mut rest = text;
        while !rest.is_empty() {
            if let Some((name, value)) = self.0.iter().find(|(_, v)| rest.starts_with(v.as_str())) {
                out.push('$');
                out.push_str(name);
                rest = &rest[value.len()..];
            } else if let Some((name, _)) = self.0.iter().find(|(name, _)| {
                rest.strip_prefix('$')
                    .is_some_and(|s| s.starts_with(name.as_str()))
            }) {
                out.push('$');
                out.push_str(name);
                rest = &rest[1 + name.len()..];
            } else {
                let ch = rest.chars().next().unwrap();
                out.push(ch);
                rest = &rest[ch.len_utf8()..];
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_longest_secret_first() {
        let secrets = Secrets::from_pairs(
            [
                ("H5I_SECRET_SHORT".into(), "demo".into()),
                ("JAYNET_BROWSER_SECRET_LONG".into(), "demovalue".into()),
            ]
            .into_iter(),
        );
        assert_eq!(
            secrets.redact("demovalue demo"),
            "$JAYNET_BROWSER_SECRET_LONG $H5I_SECRET_SHORT"
        );
    }

    #[test]
    fn scrubs_controls_and_truncates_at_character_boundaries() {
        assert_eq!(
            scrub_text("a\u{202e}\x1b\nb"),
            "a\nb [2 control characters removed]"
        );
        let long = "x".repeat(MAX_STRING - 1) + "é";
        assert!(scrub_text(&long).ends_with("[2 more bytes not relayed]"));
    }
}

#[test]
fn masking_is_single_pass() {
    let secrets = Secrets::from_pairs(
        [
            ("H5I_SECRET_X".into(), "four".into()),
            ("H5I_SECRET_Y".into(), "H5I_SECRET".into()),
        ]
        .into_iter(),
    );
    assert_eq!(secrets.redact("four"), "$H5I_SECRET_X");
    assert!(!clean("…[4 more bytes not relayed]").1);
    assert!(clean(&"x".repeat(MAX_STRING + 1)).1);
    assert_eq!(clean("\u{061C}A").0, "A [1 control characters removed]");
}
