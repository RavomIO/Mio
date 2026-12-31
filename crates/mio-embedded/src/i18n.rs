//! Zero-allocation, `#![no_std]` multi-language message catalog and placeholder validation.
//!
//! Provides stable message IDs, locale lookup with fallback, order-independent `{name}` /
//! `{name:type}` placeholder formatting via [`FixedText`] (no `core::fmt` overhead), and
//! source-line validation for duplicate IDs and placeholder name/type mismatches.

use crate::text::FixedText;

/// Supported UI locales.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Locale {
    /// English (default fallback).
    En,
    /// Simplified Chinese.
    Zh,
}

impl Locale {
    /// Default fallback locale used when a translation is missing.
    pub const FALLBACK: Self = Self::En;
}

/// Supported placeholder value types in message templates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PlaceholderType {
    /// UTF-8 string slice (`{name}` or `{name:str}`).
    Str,
    /// Unsigned 32-bit decimal integer (`{name:u32}`).
    U32,
    /// Signed 32-bit decimal integer (`{name:i32}`).
    I32,
    /// Fixed-point tenths integer with 1 decimal place (`{name:fixed1dp}`).
    Fixed1dp,
}

impl PlaceholderType {
    /// Parses a placeholder type annotation after `:`.
    pub const fn parse(bytes: &[u8]) -> Option<Self> {
        if eq_bytes(bytes, b"str") {
            Some(Self::Str)
        } else if eq_bytes(bytes, b"u32") {
            Some(Self::U32)
        } else if eq_bytes(bytes, b"i32") {
            Some(Self::I32)
        } else if eq_bytes(bytes, b"fixed1dp") {
            Some(Self::Fixed1dp)
        } else {
            None
        }
    }
}

/// Runtime argument value for placeholder substitution (zero-heap, zero-`core::fmt`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgValue<'a> {
    Str(&'a str),
    U32(u32),
    I32(i32),
    Fixed1dp(i32),
}

impl<'a> ArgValue<'a> {
    /// Formats this value into `out` using [`FixedText`].
    pub fn format_into<const N: usize>(&self, out: &mut FixedText<N>) {
        match *self {
            Self::Str(s) => {
                out.push_str(s);
            }
            Self::U32(v) => {
                out.push_u32(v);
            }
            Self::I32(v) => {
                out.push_i32(v);
            }
            Self::Fixed1dp(tenths) => {
                out.push_fixed_1dp(tenths);
            }
        }
    }
}

/// Named placeholder argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arg<'a> {
    pub name: &'a str,
    pub value: ArgValue<'a>,
}

/// Source-located message entry used by [`validate_catalog`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageEntry {
    pub id: &'static str,
    pub en: &'static str,
    pub zh: Option<&'static str>,
    pub line: u32,
}

/// Validation error pointing to the exact source line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum I18nError {
    DuplicateId {
        id: &'static str,
        line: u32,
    },
    MissingPlaceholder {
        id: &'static str,
        locale: Locale,
        name: &'static str,
        line: u32,
    },
    UnknownPlaceholder {
        id: &'static str,
        locale: Locale,
        name: &'static str,
        line: u32,
    },
    InvalidPlaceholderType {
        id: &'static str,
        locale: Locale,
        line: u32,
    },
    TypeMismatch {
        id: &'static str,
        locale: Locale,
        name: &'static str,
        expected: PlaceholderType,
        found: PlaceholderType,
        line: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Placeholder<'a> {
    name: &'a str,
    ty: PlaceholderType,
}

/// Byte-slice equality helper usable in `const fn`.
const fn eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Iterates over `{name}` and `{name:type}` placeholders in `template`.
fn parse_next_placeholder(
    template: &str,
    start: usize,
) -> Option<(usize, usize, &str, Option<PlaceholderType>)> {
    let bytes = template.as_bytes();
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            let open = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'}' {
                i += 1;
            }
            if i >= bytes.len() {
                return None;
            }
            let close = i;
            let inner = &bytes[open + 1..close];
            let mut colon = None;
            let mut j = 0;
            while j < inner.len() {
                if inner[j] == b':' {
                    colon = Some(j);
                    break;
                }
                j += 1;
            }
            let (name_bytes, ty) = match colon {
                Some(idx) => (&inner[..idx], PlaceholderType::parse(&inner[idx + 1..])),
                None => (inner, Some(PlaceholderType::Str)),
            };
            let name = core::str::from_utf8(name_bytes).unwrap_or("");
            return Some((open, close + 1, name, ty));
        }
        i += 1;
    }
    None
}

/// Formats `template` into `out`, substituting named `{name}` / `{name:type}` placeholders
/// in any order.
pub fn format_message<const N: usize>(template: &str, args: &[Arg<'_>], out: &mut FixedText<N>) {
    let mut cursor = 0;
    while let Some((open, after_close, name, _ty)) = parse_next_placeholder(template, cursor) {
        out.push_str(&template[cursor..open]);
        if let Some(arg) = args.iter().find(|a| a.name == name) {
            arg.value.format_into(out);
        } else {
            out.push_str(&template[open..after_close]);
        }
        cursor = after_close;
    }
    out.push_str(&template[cursor..]);
}

/// Validates a catalog slice for duplicate IDs and placeholder name/type consistency
/// between the fallback (`en`) template and each present translation (`zh`).
pub fn validate_catalog(entries: &[MessageEntry]) -> Result<(), I18nError> {
    let mut i = 0;
    while i < entries.len() {
        let entry = entries[i];
        // Duplicate ID check against earlier entries.
        let mut prev = 0;
        while prev < i {
            if entries[prev].id == entry.id {
                return Err(I18nError::DuplicateId {
                    id: entry.id,
                    line: entry.line,
                });
            }
            prev += 1;
        }
        if let Some(zh) = entry.zh {
            validate_pair(entry.id, entry.en, zh, entry.line)?;
        }
        i += 1;
    }
    Ok(())
}

fn validate_pair(
    id: &'static str,
    en: &'static str,
    zh: &'static str,
    line: u32,
) -> Result<(), I18nError> {
    // Verify all placeholders in `en` have valid types and exist in `zh` with matching types.
    let mut en_cursor = 0;
    while let Some((_open, after, name, ty)) = parse_next_placeholder(en, en_cursor) {
        let expected = ty.ok_or(I18nError::InvalidPlaceholderType {
            id,
            locale: Locale::En,
            line,
        })?;
        let found = find_placeholder(zh, name, id, Locale::Zh, line)?;
        if found.ty != expected {
            return Err(I18nError::TypeMismatch {
                id,
                locale: Locale::Zh,
                name,
                expected,
                found: found.ty,
                line,
            });
        }
        en_cursor = after;
    }

    // Verify `zh` does not introduce any unknown placeholder or invalid type.
    let mut zh_cursor = 0;
    while let Some((_open, after, name, ty)) = parse_next_placeholder(zh, zh_cursor) {
        let _found_ty = ty.ok_or(I18nError::InvalidPlaceholderType {
            id,
            locale: Locale::Zh,
            line,
        })?;
        let mut en_scan = 0;
        let mut exists = false;
        while let Some((_o, a, en_name, _en_ty)) = parse_next_placeholder(en, en_scan) {
            if en_name == name {
                exists = true;
                break;
            }
            en_scan = a;
        }
        if !exists {
            return Err(I18nError::UnknownPlaceholder {
                id,
                locale: Locale::Zh,
                name,
                line,
            });
        }
        zh_cursor = after;
    }

    Ok(())
}

fn find_placeholder<'a>(
    template: &'a str,
    target: &'static str,
    id: &'static str,
    locale: Locale,
    line: u32,
) -> Result<Placeholder<'a>, I18nError> {
    let mut cursor = 0;
    while let Some((_open, after, name, ty)) = parse_next_placeholder(template, cursor) {
        if name == target {
            let parsed_ty = ty.ok_or(I18nError::InvalidPlaceholderType { id, locale, line })?;
            return Ok(Placeholder {
                name,
                ty: parsed_ty,
            });
        }
        cursor = after;
    }
    Err(I18nError::MissingPlaceholder {
        id,
        locale,
        name: target,
        line,
    })
}

/// Defines a message catalog enum with stable `u16` IDs, source-line metadata for
/// validation, and locale lookup with fallback to English.
#[macro_export]
macro_rules! define_messages {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $(
                $variant:ident = $id:expr => {
                    en: $en:literal $(, zh: $zh:literal)? $(,)?
                }
            ),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        #[repr(u16)]
        $vis enum $name {
            $($variant = $id,)*
        }

        impl $name {
            /// Source-located entries for compile-time or test validation.
            pub const ENTRIES: &'static [$crate::i18n::MessageEntry] = &[
                $(
                    $crate::i18n::MessageEntry {
                        id: stringify!($variant),
                        en: $en,
                        zh: $crate::define_messages!(@opt $($zh)?),
                        line: line!(),
                    },
                )*
            ];

            /// Stable numeric message ID.
            #[inline]
            pub const fn id(self) -> u16 {
                self as u16
            }

            /// Returns the localized template, falling back to `en` when missing.
            #[inline]
            pub const fn template(self, locale: $crate::i18n::Locale) -> &'static str {
                match locale {
                    $crate::i18n::Locale::En => match self {
                        $(Self::$variant => $en,)*
                    },
                    $crate::i18n::Locale::Zh => match self {
                        $(Self::$variant => $crate::define_messages!(@zh_or_en $en $(, $zh)?),)*
                    },
                }
            }
        }
    };
    (@opt) => { None };
    (@opt $zh:literal) => { Some($zh) };
    (@zh_or_en $en:literal) => { $en };
    (@zh_or_en $en:literal, $zh:literal) => { $zh };
}

#[cfg(test)]
mod tests {
    use super::*;

    define_messages! {
        enum Msg {
            Connected = 1 => {
                en: "Connected to {host} on port {port:u32}",
                zh: "端口 {port:u32} 已连接 {host}",
            },
            Temp = 2 => {
                en: "Temp {val:fixed1dp}C",
                zh: "温度 {val:fixed1dp}C",
            },
            FallbackOnly = 3 => {
                en: "Ready",
            },
        }
    }

    #[test]
    fn reordered_placeholders_and_fallback() {
        assert_eq!(validate_catalog(Msg::ENTRIES), Ok(()));
        assert_eq!(Msg::Connected.id(), 1);
        assert_eq!(Msg::FallbackOnly.template(Locale::Zh), "Ready");

        let args = [
            Arg {
                name: "host",
                value: ArgValue::Str("mio.local"),
            },
            Arg {
                name: "port",
                value: ArgValue::U32(8080),
            },
        ];

        let mut en_out = FixedText::<64>::new();
        format_message(Msg::Connected.template(Locale::En), &args, &mut en_out);
        assert_eq!(en_out.as_str(), "Connected to mio.local on port 8080");

        let mut zh_out = FixedText::<64>::new();
        format_message(Msg::Connected.template(Locale::Zh), &args, &mut zh_out);
        assert_eq!(zh_out.as_str(), "端口 8080 已连接 mio.local");

        let mut temp_out = FixedText::<32>::new();
        format_message(
            Msg::Temp.template(Locale::Zh),
            &[Arg {
                name: "val",
                value: ArgValue::Fixed1dp(256),
            }],
            &mut temp_out,
        );
        assert_eq!(temp_out.as_str(), "温度 25.6C");
    }

    #[test]
    fn detects_duplicate_id_with_line() {
        let entries = [
            MessageEntry {
                id: "Hello",
                en: "Hello",
                zh: Some("你好"),
                line: 10,
            },
            MessageEntry {
                id: "Hello",
                en: "Hi",
                zh: Some("你好"),
                line: 25,
            },
        ];
        assert_eq!(
            validate_catalog(&entries),
            Err(I18nError::DuplicateId {
                id: "Hello",
                line: 25
            })
        );
    }

    #[test]
    fn detects_missing_placeholder_with_line() {
        let entries = [MessageEntry {
            id: "Port",
            en: "Host {host} port {port:u32}",
            zh: Some("节点 {host}"),
            line: 42,
        }];
        assert_eq!(
            validate_catalog(&entries),
            Err(I18nError::MissingPlaceholder {
                id: "Port",
                locale: Locale::Zh,
                name: "port",
                line: 42,
            })
        );
    }

    #[test]
    fn detects_type_mismatch_with_line() {
        let entries = [MessageEntry {
            id: "Count",
            en: "Count {n:u32}",
            zh: Some("数量 {n:i32}"),
            line: 77,
        }];
        assert_eq!(
            validate_catalog(&entries),
            Err(I18nError::TypeMismatch {
                id: "Count",
                locale: Locale::Zh,
                name: "n",
                expected: PlaceholderType::U32,
                found: PlaceholderType::I32,
                line: 77,
            })
        );
    }

    #[test]
    fn detects_unknown_placeholder_with_line() {
        let entries = [MessageEntry {
            id: "Greet",
            en: "Hello {name}",
            zh: Some("你好 {name} ({extra})"),
            line: 99,
        }];
        assert_eq!(
            validate_catalog(&entries),
            Err(I18nError::UnknownPlaceholder {
                id: "Greet",
                locale: Locale::Zh,
                name: "extra",
                line: 99,
            })
        );
    }
}
