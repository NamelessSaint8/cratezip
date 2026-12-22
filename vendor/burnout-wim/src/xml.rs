//! A small reader for the XML that a WIM file holds.
//!
//! The XML of a WIM file has elements, attributes, text and the five named
//! entities, and no more. So this reader takes those, and skips a comment,
//! a declaration and a processing instruction.

use std::borrow::Cow;

// Match CrateZip's WIM XML writer and bound recursive element destruction.
const MAX_XML_DEPTH: usize = 128;

/// One element, with the elements and the text inside it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Element<'xml> {
    pub name: &'xml str,
    pub attributes: Vec<(&'xml str, String)>,
    pub children: Vec<Element<'xml>>,
    /// The text directly inside the element, with the space at each end
    /// taken away.
    pub text: String,
}

impl<'xml> Element<'xml> {
    /// The first child with this name, which an upper or lower case does not
    /// change.
    pub fn child(&self, name: &str) -> Option<&Element<'xml>> {
        self.children
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
    }

    /// The children with this name.
    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element<'xml>> {
        self.children
            .iter()
            .filter(move |c| c.name.eq_ignore_ascii_case(name))
    }

    /// The text of the element at the end of `path`, a list of child names.
    pub fn text_at(&self, path: &[&str]) -> Option<&str> {
        path.iter()
            .try_fold(self, |at, name| at.child(name))
            .map(|at| at.text.as_str())
    }

    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Read the top element of `text`. The error says what is wrong.
pub fn parse(text: &str) -> Result<Element<'_>, String> {
    let mut document = Document::default();
    let mut rest = text;
    while let Some((plain, tag)) = rest.split_once('<') {
        document.add_text(plain)?;
        rest = document.read_tag(tag)?;
    }
    document.add_text(rest)?;
    document.finish()
}

#[derive(Default)]
struct Document<'xml> {
    stack: Vec<Element<'xml>>,
    top: Option<Element<'xml>>,
}

impl<'xml> Document<'xml> {
    fn read_tag(&mut self, tag: &'xml str) -> Result<&'xml str, String> {
        // These XML directives have distinct terminators; comments must take
        // precedence over the general declaration prefix.
        let directives = [("!--", "-->"), ("?", "?>"), ("!", ">")];
        if let Some((body, end)) = directives
            .iter()
            .find_map(|(prefix, end)| tag.strip_prefix(prefix).map(|body| (body, *end)))
        {
            return body
                .split_once(end)
                .map(|(_, rest)| rest)
                .ok_or_else(|| format!("a part has no {end}"));
        }
        let (inside, rest) = tag.split_once('>').ok_or_else(|| {
            if tag.starts_with('/') {
                "an end tag has no >"
            } else {
                "a start tag has no >"
            }
        })?;
        let element = if let Some(name) = inside.strip_prefix('/') {
            let name = name.trim();
            let element = self
                .stack
                .pop()
                .ok_or_else(|| format!("the end tag </{name}> has no start tag"))?;
            if element.name != name {
                return Err(format!(
                    "the end tag </{name}> closes the element <{}>",
                    element.name
                ));
            }
            element
        } else {
            if self.stack.len() >= MAX_XML_DEPTH {
                return Err(format!("XML nesting exceeds {MAX_XML_DEPTH} elements"));
            }
            let (inside, self_closing) = inside
                .strip_suffix('/')
                .map_or((inside, false), |tag| (tag, true));
            let element = start_tag(inside)?;
            if !self_closing {
                self.stack.push(element);
                return Ok(rest);
            }
            element
        };
        self.close(element)?;
        Ok(rest)
    }

    fn add_text(&mut self, text: &str) -> Result<(), String> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(());
        }
        let open = self
            .stack
            .last_mut()
            .ok_or("it holds text outside of any element")?;
        let decoded = decode(text)?;
        if !open.text.is_empty() {
            open.text.push(' ');
        }
        open.text.push_str(&decoded);
        Ok(())
    }

    fn close(&mut self, element: Element<'xml>) -> Result<(), String> {
        match self.stack.last_mut() {
            Some(parent) => parent.children.push(element),
            None if self.top.is_none() => self.top = Some(element),
            None => return Err("it holds more than one top element".to_string()),
        }
        Ok(())
    }

    fn finish(self) -> Result<Element<'xml>, String> {
        if let Some(open) = self.stack.last() {
            return Err(format!("the element <{}> has no end tag", open.name));
        }
        self.top.ok_or_else(|| "it holds no element".to_string())
    }
}

fn start_tag(inside: &str) -> Result<Element<'_>, String> {
    let inside = inside.trim();
    let name = inside
        .split_whitespace()
        .next()
        .ok_or("a start tag has no name")?;
    let mut element = Element {
        name,
        ..Element::default()
    };
    let mut rest = inside[name.len()..].trim_start();
    while !rest.is_empty() {
        let (key, after) = rest
            .split_once('=')
            .ok_or_else(|| format!("an attribute of <{name}> has no value"))?;
        let key = key.trim();
        let after = after.trim_start();
        let quote = after
            .chars()
            .next()
            .filter(|c| *c == '"' || *c == '\'')
            .ok_or_else(|| format!("the attribute {key} of <{name}> has no quote"))?;
        let (value, remaining) = after[1..]
            .split_once(quote)
            .ok_or_else(|| format!("the attribute {key} of <{name}> has no end quote"))?;
        element.attributes.push((key, decode(value)?.into_owned()));
        rest = remaining.trim_start();
    }
    Ok(element)
}

fn decode(text: &str) -> Result<Cow<'_, str>, String> {
    if !text.contains('&') {
        return Ok(Cow::Borrowed(text));
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((plain, escaped)) = rest.split_once('&') {
        out.push_str(plain);
        let (entity, remaining) = escaped.split_once(';').ok_or("an entity has no ;")?;
        let named = [
            ("amp", '&'),
            ("lt", '<'),
            ("gt", '>'),
            ("quot", '"'),
            ("apos", '\''),
        ];
        let c = named
            .iter()
            .find(|(name, _)| *name == entity)
            .map(|(_, value)| *value)
            .or_else(|| {
                let digits = entity.strip_prefix('#')?;
                let code = digits.strip_prefix('x').map_or_else(
                    || digits.parse().ok(),
                    |hex| u32::from_str_radix(hex, 16).ok(),
                )?;
                char::from_u32(code)
            })
            .ok_or_else(|| format!("the entity &{entity}; is not known"))?;
        out.push(c);
        rest = remaining;
    }
    out.push_str(rest);
    Ok(Cow::Owned(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elements_attributes_and_text_come_through() {
        let e = parse(
            "<?xml version=\"1.0\"?><!-- a note --><WIM><IMAGE INDEX=\"1\" X='a &amp; b'>\
             <NAME> Windows 10 Home </NAME><EMPTY/><VERSION><BUILD>19041</BUILD></VERSION>\
             </IMAGE><IMAGE INDEX=\"2\"/></WIM>",
        )
        .unwrap();
        assert_eq!(e.name, "WIM");
        let images: Vec<_> = e.children_named("image").collect();
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].attribute("index"), Some("1"));
        assert_eq!(images[0].attribute("X"), Some("a & b"));
        assert_eq!(images[0].text_at(&["NAME"]), Some("Windows 10 Home"));
        assert_eq!(images[0].text_at(&["VERSION", "BUILD"]), Some("19041"));
        assert_eq!(images[0].text_at(&["EMPTY"]), Some(""));
        assert_eq!(images[0].text_at(&["NOTHING"]), None);
        assert_eq!(images[1].attribute("INDEX"), Some("2"));
    }

    #[test]
    fn the_entities_are_decoded() {
        let e = parse("<A>&lt;x&gt; &quot;&apos; &#65;&#x42;</A>").unwrap();
        assert_eq!(e.text, "<x> \"' AB");
        assert!(parse("<A>&nope;</A>").unwrap_err().contains("&nope;"));
        assert!(parse("<A>&amp</A>").unwrap_err().contains("no ;"));
    }

    #[test]
    fn text_separated_by_children_and_comments_keeps_its_spacing() {
        assert_eq!(
            parse("<A>one<B/>two<!--note-->three</A>").unwrap().text,
            "one two three"
        );
        let root = parse("<A x='&amp;' X='second'> one &amp;<B/>two<!--note-->three &#x1f600;</A>")
            .unwrap();
        assert_eq!(root.text_at(&[]), Some("one & two three 😀"));
        assert_eq!(root.attribute("X"), Some("&"));
        assert_eq!(root.text_at(&["B", "missing"]), None);
        assert_eq!(
            parse("<A>one<B/>two &missing;</A>").unwrap_err(),
            "the entity &missing; is not known"
        );
    }

    #[test]
    fn declarations_are_ignored_before_the_root() {
        assert_eq!(
            parse("<!--note--><?xml?><!DOCTYPE WIM><WIM/>")
                .unwrap()
                .name,
            "WIM"
        );
    }

    #[test]
    fn nesting_is_bounded_for_open_and_empty_elements() {
        let open = "<A>".repeat(MAX_XML_DEPTH);
        let close = "</A>".repeat(MAX_XML_DEPTH);
        assert!(parse(&format!("{open}{close}")).is_ok());
        for child in ["<B></B>", "<B/>"] {
            let error = parse(&format!("{open}{child}{close}")).unwrap_err();
            assert!(error.contains("XML nesting exceeds"));
        }
    }

    #[test]
    fn a_broken_document_says_what_is_wrong() {
        for (text, says) in [
            ("<A><B></A>", "</A> closes the element <B>"),
            ("<A>", "<A> has no end tag"),
            ("</A>", "has no start tag"),
            ("text", "outside of any element"),
            ("<A/><B/>", "more than one top element"),
            ("", "holds no element"),
            ("<A x=1/>", "has no quote"),
            ("<A x/>", "has no value"),
            ("<>", "a start tag has no name"),
            ("<A", "has no >"),
            ("</A", "an end tag has no >"),
            ("<!--note", "a part has no -->"),
            ("<?xml", "a part has no ?>"),
            ("<!DOCTYPE WIM", "a part has no >"),
        ] {
            let e = parse(text).unwrap_err();
            assert!(e.contains(says), "{text:?} gave {e:?}");
        }
    }
}
