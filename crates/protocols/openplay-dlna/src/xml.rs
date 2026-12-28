//! A tiny, bounded XML tree for device descriptions and SOAP replies.
//!
//! Device XML is untrusted input. The caller caps its size before it gets here;
//! this caps depth and element count. quick-xml never expands entities other than
//! the five predefined ones and character references, so a DOCTYPE cannot make
//! the document grow.

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::DlnaError;

const MAX_DEPTH: usize = 32;
const MAX_ELEMENTS: usize = 4096;

/// One element: its local name (namespace prefix dropped), its text and its
/// children.
#[derive(Debug, Default)]
pub(crate) struct Element {
    pub name: String,
    pub text: String,
    pub children: Vec<Element>,
}

impl Element {
    /// The first child called `name`.
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }

    /// Every child called `name`.
    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// Trimmed text of the first child called `name`.
    pub fn child_text(&self, name: &str) -> Option<&str> {
        self.child(name).map(|c| c.text.trim())
    }

    /// First element called `name`, this one included, depth first.
    pub fn find(&self, name: &str) -> Option<&Element> {
        if self.name == name {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.find(name))
    }
}

/// Parses `xml` into its root element.
pub(crate) fn parse(xml: &str) -> Result<Element, DlnaError> {
    let mut reader = Reader::from_str(xml);
    let mut stack: Vec<Element> = Vec::new();
    let mut count = 0usize;

    let too_big = || DlnaError::Xml("document too deep or too many elements".into());

    loop {
        let event = reader
            .read_event()
            .map_err(|e| DlnaError::Xml(e.to_string()))?;
        match event {
            Event::Start(e) => {
                count += 1;
                if count > MAX_ELEMENTS || stack.len() >= MAX_DEPTH {
                    return Err(too_big());
                }
                stack.push(Element {
                    name: e.local_name().as_ref().to_string(),
                    ..Default::default()
                });
            }
            Event::Empty(e) => {
                count += 1;
                if count > MAX_ELEMENTS || stack.len() >= MAX_DEPTH {
                    return Err(too_big());
                }
                let el = Element {
                    name: e.local_name().as_ref().to_string(),
                    ..Default::default()
                };
                match stack.last_mut() {
                    Some(parent) => parent.children.push(el),
                    None => return Ok(el),
                }
            }
            Event::End(_) => {
                let el = stack
                    .pop()
                    .ok_or_else(|| DlnaError::Xml("unbalanced end tag".into()))?;
                match stack.last_mut() {
                    Some(parent) => parent.children.push(el),
                    None => return Ok(el),
                }
            }
            Event::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&t.xml10_content());
                }
            }
            Event::CData(c) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&c);
                }
            }
            Event::GeneralRef(r) => {
                if let Some(top) = stack.last_mut() {
                    if r.is_char_ref() {
                        if let Ok(Some(ch)) = r.resolve_char_ref() {
                            top.text.push(ch);
                        }
                    } else if let Some(s) = quick_xml::escape::resolve_predefined_entity(&r) {
                        top.text.push_str(s);
                    }
                    // Any other entity is dropped, never expanded.
                }
            }
            Event::Eof => return Err(DlnaError::Xml("no complete root element".into())),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_a_tree_with_local_names_and_entities() {
        let root = parse(
            r#"<?xml version="1.0"?><s:Envelope xmlns:s="x"><s:Body><a>Tom &amp; &#74;erry<![CDATA[<b>]]></a><e/></s:Body></s:Envelope>"#,
        )
        .unwrap();
        assert_eq!(root.name, "Envelope");
        let a = root.find("a").unwrap();
        assert_eq!(a.text, "Tom & Jerry<b>");
        assert!(root.find("e").is_some());
    }

    #[test]
    fn refuses_deep_documents() {
        let xml = "<a>".repeat(MAX_DEPTH + 1) + &"</a>".repeat(MAX_DEPTH + 1);
        assert!(parse(&xml).is_err());
    }

    #[test]
    fn refuses_truncated_and_mismatched_documents() {
        assert!(parse("<a><b></b>").is_err());
        assert!(parse("<a><b></a>").is_err());
    }

    #[test]
    fn does_not_expand_custom_entities() {
        let xml = r#"<!DOCTYPE a [<!ENTITY x "boom">]><a>&x;&x;</a>"#;
        let root = parse(xml).unwrap();
        assert_eq!(root.text, "");
    }
}
