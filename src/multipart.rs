//! Reading a `multipart/form-data` body, the way a browser sends a file with the fields of its form.

use std::{collections::HashMap, sync::LazyLock};

use memchr::memmem;
use regex::Regex;

/// A form's fields and files. The files borrow the body they were read from.
#[derive(Debug, Default)]
pub struct Form<'a> {
    pub fields: HashMap<String, String>,
    pub files: Vec<File<'a>>,
}

#[derive(Debug)]
pub struct File<'a> {
    /// The field of the form it came in.
    pub field: String,
    pub name: String,
    pub content_type: String,
    pub data: &'a [u8],
}

/// The boundary that `multipart/form-data; boundary=----x` announces.
pub fn boundary(content_type: &str) -> Option<String> {
    params(content_type)
        .into_iter()
        .find(|(key, _)| key == "boundary")
        .map(|(_, value)| value)
        .filter(|b| !b.is_empty())
}

pub fn parse<'a>(body: &'a [u8], boundary: &str) -> Result<Form<'a>, String> {
    let first = format!("--{boundary}");
    let between = format!("\r\n--{boundary}");
    let mut at = memmem::find(body, first.as_bytes()).ok_or("the form is empty")? + first.len();
    let mut form = Form::default();
    loop {
        let rest = &body[at..];
        if rest.starts_with(b"--") {
            return Ok(form);
        }
        if !rest.starts_with(b"\r\n") {
            return Err("a part of the form is malformed".into());
        }
        let start = at + 2;
        let head_length = memmem::find(&body[start..], b"\r\n\r\n").ok_or("a part of the form has no end")?;
        let head = Head::read(&String::from_utf8_lossy(&body[start..start + head_length]));
        let content = start + head_length + 4;
        let length = memmem::find(&body[content..], between.as_bytes()).ok_or("the form ends early")?;
        let data = &body[content..content + length];
        match head.filename {
            Some(name) => form.files.push(File { field: head.name, name, content_type: head.content_type, data }),
            None => {
                form.fields.insert(head.name, String::from_utf8_lossy(data).into_owned());
            }
        }
        at = content + length + between.len();
    }
}

struct Head {
    name: String,
    filename: Option<String>,
    content_type: String,
}

impl Head {
    fn read(text: &str) -> Head {
        let mut head = Head { name: String::new(), filename: None, content_type: String::new() };
        for line in text.split("\r\n") {
            let Some((key, value)) = line.split_once(':') else { continue };
            match key.trim().to_ascii_lowercase().as_str() {
                "content-type" => head.content_type = value.trim().to_ascii_lowercase(),
                "content-disposition" => {
                    for (key, value) in params(value) {
                        match key.as_str() {
                            "name" => head.name = value,
                            "filename" => head.filename = Some(value),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        head
    }
}

/// The `key=value` parameters of a header, lowercase keys, a quoted value taken whole: `filename="a; b.png"`.
fn params(header: &str) -> Vec<(String, String)> {
    static PARAM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"([A-Za-z0-9_*-]+)\s*=\s*(?:"([^"]*)"|([^;\s]*))"#).expect("a valid pattern"));
    PARAM
        .captures_iter(header)
        .map(|found| {
            let value = found.get(2).or(found.get(3)).map_or("", |value| value.as_str());
            (found[1].to_ascii_lowercase(), value.to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_form_gives_its_fields_and_files() {
        let body = b"preamble\r\n------x\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\nA shot\r\n\
            ------x\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a; b.png\"\r\n\
            Content-Type: image/PNG\r\n\r\n\x89PNG\r\n--not the end\r\n------x--\r\n";
        let form = parse(body, "----x").unwrap();
        assert_eq!(form.fields["name"], "A shot");
        assert_eq!(form.files.len(), 1);
        let file = &form.files[0];
        assert_eq!(
            (file.field.as_str(), file.name.as_str(), file.content_type.as_str()),
            ("file", "a; b.png", "image/png")
        );
        assert_eq!(file.data, b"\x89PNG\r\n--not the end");
    }

    #[test]
    fn a_broken_form_is_refused() {
        assert!(parse(b"nothing here", "x").is_err());
        assert!(parse(b"--x\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nno end", "x").is_err());
        assert_eq!(boundary("multipart/form-data; boundary=\"q r\""), Some("q r".into()));
        assert_eq!(boundary("multipart/form-data; Boundary=abc"), Some("abc".into()));
        assert_eq!(boundary("multipart/form-data"), None);
    }
}
