//! Changes one member of a JSON file as text. All other bytes of the file stay the same.
//! (A parse and a new write would change the key order and large numbers.)

use serde_json::Value;

struct Member {
    key: String,
    /// The start of the key (the quote) and the end of the value.
    start: usize,
    value: usize,
    end: usize,
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn skip_string(b: &[u8], mut i: usize) -> usize {
    i += 1;
    while i < b.len() && b[i] != b'"' {
        i += if b[i] == b'\\' { 2 } else { 1 };
    }
    i + 1
}

/// The end of the value that starts at `i`. The text is valid JSON (the caller parsed it before).
fn skip_value(b: &[u8], mut i: usize) -> usize {
    match b.get(i) {
        Some(b'"') => skip_string(b, i),
        Some(b'{' | b'[') => {
            let mut depth = 0;
            while i < b.len() {
                match b[i] {
                    b'"' => {
                        i = skip_string(b, i);
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return i + 1;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            i
        }
        _ => {
            while i < b.len() && !matches!(b[i], b',' | b'}' | b']') && !b[i].is_ascii_whitespace()
            {
                i += 1;
            }
            i
        }
    }
}

/// The members of the object that starts at `open` (the brace), and the position of the closing brace.
fn members(text: &str, open: usize) -> (Vec<Member>, usize) {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = skip_ws(b, open + 1);
    while i < b.len() && b[i] == b'"' {
        let start = i;
        let key_end = skip_string(b, i);
        let key = serde_json::from_str(&text[start..key_end]).unwrap_or_default();
        let value = skip_ws(b, skip_ws(b, key_end) + 1);
        let end = skip_value(b, value);
        out.push(Member {
            key,
            start,
            value,
            end,
        });
        i = skip_ws(b, end);
        if b.get(i) == Some(&b',') {
            i = skip_ws(b, i + 1);
        }
    }
    (out, i)
}

fn find<'a>(list: &'a [Member], key: &str) -> Result<Option<&'a Member>, String> {
    let mut it = list.iter().filter(|m| m.key == key);
    let first = it.next();
    match it.next() {
        Some(_) => Err(format!("The file has the key \"{key}\" two times.")),
        None => Ok(first),
    }
}

/// The white space before the first member. It gives the indent of the file.
fn lead(text: &str, open: usize, list: &[Member], parent: &str) -> String {
    match list.first() {
        Some(m) => text[open + 1..m.start].to_string(),
        None => format!("{parent}  "),
    }
}

fn pretty(value: &Value, lead: &str) -> String {
    let text = serde_json::to_string_pretty(value).unwrap_or_default();
    if lead.contains('\n') {
        text.replace('\n', lead)
    } else {
        text
    }
}

/// Puts `"key": value` in the object at `open`.
fn put(
    text: &mut String,
    open: usize,
    key: &str,
    value: &Value,
    parent: &str,
) -> Result<(), String> {
    let (list, close) = members(text, open);
    let lead = lead(text, open, &list, parent);
    let body = pretty(value, &lead);
    if let Some(m) = find(&list, key)? {
        text.replace_range(m.value..m.end, &body);
        return Ok(());
    }
    let member = format!("{}: {body}", Value::from(key));
    match list.last() {
        Some(m) => text.insert_str(m.end, &format!(",{lead}{member}")),
        None => text.replace_range(open + 1..close, &format!("{lead}{member}{parent}")),
    }
    Ok(())
}

fn parse(text: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| {
        format!(
            "The file is not valid JSON (line {}). Correct it first.",
            e.line()
        )
    })?;
    if v.is_object() {
        Ok(v)
    } else {
        Err("The file is not a JSON object.".into())
    }
}

/// Sets `text[section][key] = value`. An empty text counts as `{}`.
pub fn set(text: &str, section: &str, key: &str, value: &Value) -> Result<String, String> {
    let mut out = if text.trim().is_empty() {
        "{}\n".to_string()
    } else {
        text.to_string()
    };
    let before = parse(&out)?;
    let open = skip_ws(out.as_bytes(), 0);
    let (root, _) = members(&out, open);
    let newline = if out.contains("\r\n") { "\r\n" } else { "\n" };
    match find(&root, section)? {
        Some(m) if out.as_bytes()[m.value] == b'{' => {
            let parent = lead(&out, open, &root, newline);
            put(&mut out, m.value, key, value, &parent)?;
        }
        Some(_) => return Err(format!("\"{section}\" in the file is not an object.")),
        None => {
            let mut map = serde_json::Map::new();
            map.insert(key.into(), value.clone());
            put(&mut out, open, section, &Value::Object(map), newline)?;
        }
    }
    let mut want = before;
    let obj = want
        .as_object_mut()
        .ok_or("The file is not a JSON object.")?;
    obj.entry(section)
        .or_insert_with(|| Value::Object(Default::default()))[key] = value.clone();
    check(&out, &want)?;
    Ok(out)
}

/// Removes `text[section][key]`. Gives `None` when the key is not there.
pub fn remove(text: &str, section: &str, key: &str) -> Result<Option<String>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let mut want = parse(text)?;
    let open = skip_ws(text.as_bytes(), 0);
    let (root, _) = members(text, open);
    let Some(sec) = find(&root, section)?.filter(|m| text.as_bytes()[m.value] == b'{') else {
        return Ok(None);
    };
    let (list, _) = members(text, sec.value);
    find(&list, key)?;
    let Some(i) = list.iter().position(|m| m.key == key) else {
        return Ok(None);
    };
    // Cut the comma before the member, or the comma after it when it is the first one.
    let (from, to) = if i > 0 {
        (list[i - 1].end, list[i].end)
    } else if let Some(next) = list.get(1) {
        (list[0].start, next.start)
    } else {
        (list[0].start, list[0].end)
    };
    let mut out = text.to_string();
    out.replace_range(from..to, "");
    if let Some(o) = want.get_mut(section).and_then(Value::as_object_mut) {
        o.remove(key);
    }
    check(&out, &want)?;
    Ok(Some(out))
}

/// The value of `text[section][key]`.
pub fn get(text: &str, section: &str, key: &str) -> Result<Option<Value>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    Ok(parse(text)?.get(section).and_then(|s| s.get(key)).cloned())
}

/// Reads the new text again. All other content must be the same as before.
fn check(text: &str, want: &Value) -> Result<(), String> {
    match serde_json::from_str::<Value>(text) {
        Ok(v) if v == *want => Ok(()),
        _ => Err("The change of the file is not safe. The file stays as it is.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const S: &str = "mcpServers";

    #[test]
    fn set_and_remove_keep_all_other_bytes() {
        let v = json!({"command": "C:\\Program Files\\x.exe", "args": ["--app", "claude"]});
        let cases = [
            "{}",
            "{ }\n",
            "",
            "{\n  \"globalShortcut\": \"\"\n}\n",
            "{\n\t\"z\": 1.0,\n\t\"a\": 123456789012345678901234567890,\n\t\"mcpServers\": {\n\t\t\"files\": {\"command\": \"npx\", \"env\": {\"K\": \"a}\\\"{,\"}}\n\t}\n}",
            "{\"mcpServers\":{},\"b\":[1,{\"mcpServers\":2}]}",
            "{\r\n  \"mcpServers\": {\r\n    \"a\": {}\r\n  }\r\n}\r\n",
            "{\"mcpServers\":{\"rasidu\":{\"command\":\"old\"},\"b\":{\"x\":null}},\"\\u0063\":true}",
        ];
        for text in cases {
            let out = set(text, S, "rasidu", &v).unwrap_or_else(|e| panic!("{text}: {e}"));
            assert_eq!(get(&out, S, "rasidu").unwrap(), Some(v.clone()), "{out}");
            // A second set gives the same text.
            assert_eq!(set(&out, S, "rasidu", &v).unwrap(), out);
            let back = remove(&out, S, "rasidu").unwrap().unwrap();
            assert_eq!(get(&back, S, "rasidu").unwrap(), None);
            if get(text, S, "files").unwrap().is_some() || text.contains("\"a\": {}") {
                assert_eq!(back, text, "the file is the same as before");
            }
        }
        let out = set("{\n  \"a\": 1\n}\n", S, "rasidu", &json!({"command": "x"})).unwrap();
        assert_eq!(
            out,
            "{\n  \"a\": 1,\n  \"mcpServers\": {\n    \"rasidu\": {\n      \"command\": \"x\"\n    }\n  }\n}\n"
        );
    }

    #[test]
    fn remove_the_first_and_the_only_entry() {
        let two = "{\"mcpServers\": {\"rasidu\": 1, \"b\": 2}}";
        assert_eq!(
            remove(two, S, "rasidu").unwrap().unwrap(),
            "{\"mcpServers\": {\"b\": 2}}"
        );
        assert_eq!(remove("{\"mcpServers\": {}}", S, "rasidu").unwrap(), None);
        assert_eq!(remove("{}", S, "rasidu").unwrap(), None);
    }

    #[test]
    fn a_file_that_does_not_parse_is_refused() {
        for bad in [
            "{",
            "[]",
            "{\"a\": 1,}",
            "// note\n{}",
            "{\"mcpServers\": []}",
            "{\"mcpServers\": {}, \"mcpServers\": {}}",
        ] {
            assert!(set(bad, S, "rasidu", &json!({})).is_err(), "{bad}");
        }
        assert!(remove("{", S, "rasidu").is_err());
    }
}
