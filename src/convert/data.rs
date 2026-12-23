//! Structured data (ported from Shiftdial's data.py): JSON, JSON Lines,
//! YAML, TOML and XML into each other, and tables as CSV or XLSX.
//! XML follows xmltodict's shape ("@attr", "#text", repeated elements as
//! lists) and never expands entities.

use super::{Ctx, Error, Output, Result};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn convert(paths: &[PathBuf], fmt: &str, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let mut outputs = Vec::new();
    for (i, src) in paths.iter().enumerate() {
        ctx.check()?;
        ctx.report(
            i as f32 / paths.len() as f32,
            &format!("{} → {}", name_of(src), fmt.to_ascii_uppercase()),
        );
        let obj = read(src)?;
        let out = Output::next_to(src, fmt);
        write(&obj, &out.tmp, fmt)?;
        outputs.push(out.commit()?);
    }
    ctx.report(1.0, "Done");
    Ok(outputs)
}

pub fn read(src: &Path) -> Result<Value> {
    let ext = super::ext_of(src);
    let text = super::media::read_text(&std::fs::read(src)?);
    let bad = |e: String| Error::Msg(format!("Can't read {}: {e}", name_of(src)));
    match ext.as_str() {
        "csv" | "tsv" => Ok(Value::Array(
            read_table(&text, ext == "tsv")
                .into_iter()
                .map(Value::Object)
                .collect(),
        )),
        "json" => serde_json::from_str(&text).map_err(|e| bad(e.to_string())),
        "jsonl" | "ndjson" => text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).map_err(|e| bad(e.to_string())))
            .collect::<Result<Vec<_>>>()
            .map(Value::Array),
        "yaml" | "yml" => {
            let v: serde_yaml_ng::Value =
                serde_yaml_ng::from_str(&text).map_err(|e| bad(e.to_string()))?;
            serde_json::to_value(v).map_err(|e| bad(e.to_string()))
        }
        "toml" => {
            let v: toml::Value = toml::from_str(&text).map_err(|e| bad(e.to_string()))?;
            serde_json::to_value(v).map_err(|e| bad(e.to_string()))
        }
        "xml" => xml_to_value(&text).map_err(bad),
        _ => Err(Error::Msg(format!("Can't read {}", name_of(src)))),
    }
}

pub fn write(obj: &Value, out: &Path, fmt: &str) -> Result<()> {
    let text = match fmt {
        "json" => serde_json::to_string_pretty(obj).map_err(|e| e.to_string())? + "\n",
        "jsonl" => {
            let rows = match obj {
                Value::Array(a) => a.clone(),
                other => vec![other.clone()],
            };
            let mut s = String::new();
            for r in rows {
                s += &serde_json::to_string(&r).map_err(|e| e.to_string())?;
                s.push('\n');
            }
            s
        }
        "yaml" => serde_yaml_ng::to_string(obj).map_err(|e| e.to_string())?,
        "toml" => {
            // TOML's top level must be a table, and it has no null.
            let table = match obj {
                Value::Object(_) => obj.clone(),
                other => {
                    let mut m = Map::new();
                    m.insert("items".into(), other.clone());
                    Value::Object(m)
                }
            };
            let tv = json_to_toml(&table)?;
            toml::to_string_pretty(&tv).map_err(|e| e.to_string())?
        }
        "xml" => value_to_xml(obj),
        "csv" => {
            let (cols, rows) = table(obj);
            let mut s = String::from("\u{feff}"); // BOM: Excel then reads UTF-8
            s += &csv_line(cols.iter().map(String::as_str));
            for r in &rows {
                let cells: Vec<String> = cols.iter().map(|c| cell(r.get(c))).collect();
                s += &csv_line(cells.iter().map(String::as_str));
            }
            s
        }
        "xlsx" => {
            let (cols, rows) = table(obj);
            return write_xlsx(out, &cols, &rows);
        }
        _ => {
            return Err(Error::Msg(format!(
                "Can't write {}",
                fmt.to_ascii_uppercase()
            )));
        }
    };
    std::fs::write(out, text)?;
    Ok(())
}

fn json_to_toml(v: &Value) -> Result<toml::Value> {
    Ok(match v {
        Value::Null => {
            return Err(Error::Msg(
                "This data can't be written as TOML: it has null values".into(),
            ));
        }
        Value::Bool(b) => toml::Value::Boolean(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => toml::Value::Integer(i),
            None => toml::Value::Float(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => toml::Value::String(s.clone()),
        Value::Array(a) => toml::Value::Array(a.iter().map(json_to_toml).collect::<Result<_>>()?),
        Value::Object(m) => {
            let mut t = toml::Table::new();
            for (k, v) in m {
                t.insert(k.clone(), json_to_toml(v)?);
            }
            toml::Value::Table(t)
        }
    })
}

// ---------------------------------------------------------------------------
// Tables.

/// Any data as rows: a list of objects, the one list inside an object, or
/// one row. Columns in first-seen order.
fn table(obj: &Value) -> (Vec<String>, Vec<Map<String, Value>>) {
    let list: Vec<Value> = match obj {
        Value::Object(m) => {
            let lists: Vec<&Value> = m.values().filter(|v| v.is_array()).collect();
            if m.len() == 1 && lists.len() == 1 {
                lists[0].as_array().cloned().unwrap_or_default()
            } else {
                vec![obj.clone()]
            }
        }
        Value::Array(a) => a.clone(),
        other => vec![other.clone()],
    };
    let rows: Vec<Map<String, Value>> = list
        .into_iter()
        .map(|r| match r {
            Value::Object(m) => m,
            other => {
                let mut m = Map::new();
                m.insert("value".into(), other);
                m
            }
        })
        .collect();
    let mut cols: Vec<String> = Vec::new();
    for r in &rows {
        for k in r.keys() {
            if !cols.contains(k) {
                cols.push(k.clone());
            }
        }
    }
    (cols, rows)
}

fn cell(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(v @ (Value::Array(_) | Value::Object(_))) => v.to_string(),
        Some(v) => v.to_string(),
    }
}

fn csv_line<'a>(cells: impl Iterator<Item = &'a str>) -> String {
    let quoted: Vec<String> = cells
        .map(|c| {
            if c.contains([',', '"', '\n', '\r']) {
                format!("\"{}\"", c.replace('"', "\"\""))
            } else {
                c.to_string()
            }
        })
        .collect();
    quoted.join(",") + "\r\n"
}

/// The delimiter used most in the first line (outside quotes).
fn sniff(text: &str) -> char {
    let first = text.lines().next().unwrap_or("");
    let mut best = (',', 0);
    for d in [',', ';', '\t', '|'] {
        let mut n = 0;
        let mut quoted = false;
        for c in first.chars() {
            match c {
                '"' => quoted = !quoted,
                c if c == d && !quoted => n += 1,
                _ => {}
            }
        }
        if n > best.1 {
            best = (d, n);
        }
    }
    best.0
}

/// CSV/TSV with a header row -> row objects (RFC 4180 quoting).
pub fn read_table(text: &str, tsv: bool) -> Vec<Map<String, Value>> {
    let text = text.trim_start_matches('\u{feff}');
    let d = if tsv { '\t' } else { sniff(text) };
    let mut records: Vec<Vec<String>> = Vec::new();
    let (mut rec, mut field) = (Vec::new(), String::new());
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                c => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            c if c == d => rec.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                rec.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut rec));
            }
            c => field.push(c),
        }
    }
    if !field.is_empty() || !rec.is_empty() {
        rec.push(field);
        records.push(rec);
    }
    let mut it = records
        .into_iter()
        .filter(|r| !(r.len() == 1 && r[0].is_empty()));
    let first = it.next().unwrap_or_default();
    let rest: Vec<Vec<String>> = it.collect();
    // Every column keeps its own name: repeated or missing ones get one,
    // or their values would be lost.
    let width = rest
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(0)
        .max(first.len());
    let mut header: Vec<Option<String>> = Vec::with_capacity(width);
    for i in 0..width {
        let base = match first.get(i).map(|h| h.trim()) {
            Some(h) if !h.is_empty() => first[i].clone(),
            _ if rest.iter().all(|r| r.get(i).is_none_or(String::is_empty)) => {
                header.push(None); // an empty column
                continue;
            }
            _ => format!("column {}", i + 1),
        };
        let mut name = base.clone();
        let mut n = 2;
        while header.contains(&Some(name.clone())) {
            name = format!("{base} ({n})");
            n += 1;
        }
        header.push(Some(name));
    }
    rest.into_iter()
        .map(|r| {
            let mut m = Map::new();
            for (i, h) in header.iter().enumerate() {
                let Some(h) = h else { continue };
                m.insert(
                    h.clone(),
                    Value::String(r.get(i).cloned().unwrap_or_default()),
                );
            }
            m
        })
        .collect()
}

fn esc(s: &str) -> String {
    // Control characters aren't allowed in XML at all.
    s.replace(|c: char| c < ' ' && !matches!(c, '\t' | '\n' | '\r'), "")
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn col_name(mut i: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (i % 26) as u8) as char);
        if i < 26 {
            return s;
        }
        i = i / 26 - 1;
    }
}

/// A one-sheet XLSX (inline strings, numbers as numbers).
fn write_xlsx(out: &Path, cols: &[String], rows: &[Map<String, Value>]) -> Result<()> {
    use std::io::Write;
    let mut sheet = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>",
    );
    let cell_xml = |r: usize, c: usize, v: Option<&Value>| -> String {
        let at = format!("{}{}", col_name(c), r + 1);
        match v {
            Some(Value::Number(n)) => format!("<c r=\"{at}\"><v>{n}</v></c>"),
            Some(Value::Bool(b)) => format!("<c r=\"{at}\" t=\"b\"><v>{}</v></c>", u8::from(*b)),
            None | Some(Value::Null) => String::new(),
            other => format!(
                "<c r=\"{at}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
                esc(&cell(other))
            ),
        }
    };
    sheet += "<row r=\"1\">";
    for (c, name) in cols.iter().enumerate() {
        sheet += &cell_xml(0, c, Some(&Value::String(name.clone())));
    }
    sheet += "</row>";
    for (r, row) in rows.iter().enumerate() {
        sheet += &format!("<row r=\"{}\">", r + 2);
        for (c, name) in cols.iter().enumerate() {
            sheet += &cell_xml(r + 1, c, row.get(name));
        }
        sheet += "</row>";
    }
    sheet += "</sheetData></worksheet>";
    let files: [(&str, &str); 5] = [
        (
            "[Content_Types].xml",
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/></Types>",
        ),
        (
            "_rels/.rels",
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>",
        ),
        (
            "xl/workbook.xml",
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>",
        ),
        (
            "xl/_rels/workbook.xml.rels",
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/></Relationships>",
        ),
        ("xl/worksheets/sheet1.xml", &sheet),
    ];
    let mut zip = zip::ZipWriter::new(std::fs::File::create(out)?);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, body) in files {
        zip.start_file(name, opts).map_err(|e| e.to_string())?;
        zip.write_all(body.as_bytes())?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

// ---------------------------------------------------------------------------
// XML (xmltodict's shape).

fn xml_to_value(text: &str) -> std::result::Result<Value, String> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(text);
    // (element name, its object, collected text)
    let mut stack: Vec<(String, Map<String, Value>, String)> = Vec::new();
    let mut root: Option<Value> = None;
    let attrs =
        |e: &quick_xml::events::BytesStart| -> std::result::Result<Map<String, Value>, String> {
            let mut m = Map::new();
            for a in e.attributes() {
                let a = a.map_err(|e| e.to_string())?;
                let k = String::from_utf8_lossy(a.key.as_ref()).into_owned();
                let v = a
                    .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                    .map_err(|e| e.to_string())?
                    .into_owned();
                m.insert(format!("@{k}"), Value::String(v));
            }
            Ok(m)
        };
    let finish = |obj: Map<String, Value>, text: String| -> Value {
        // Like xmltodict: surrounding whitespace (indentation) isn't text.
        let text = text.trim().to_string();
        match (obj.is_empty(), text.is_empty()) {
            (true, true) => Value::Null,
            (true, false) => Value::String(text),
            (false, true) => Value::Object(obj),
            (false, false) => {
                let mut o = obj;
                o.insert("#text".into(), Value::String(text));
                Value::Object(o)
            }
        }
    };
    let add = |parent: &mut Map<String, Value>, name: String, v: Value| match parent.get_mut(&name)
    {
        Some(Value::Array(a)) => a.push(v),
        Some(existing) => {
            let first = existing.take();
            *existing = Value::Array(vec![first, v]);
        }
        None => {
            parent.insert(name, v);
        }
    };
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                stack.push((name, attrs(&e)?, String::new()));
            }
            Event::Empty(e) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                let v = finish(attrs(&e)?, String::new());
                match stack.last_mut() {
                    Some((_, obj, _)) => add(obj, name, v),
                    None => {
                        let mut m = Map::new();
                        m.insert(name, v);
                        root = Some(Value::Object(m));
                    }
                }
            }
            Event::Text(t) => {
                if let Some((_, _, text)) = stack.last_mut() {
                    text.push_str(&t.decode().map_err(|e| e.to_string())?);
                }
            }
            Event::CData(t) => {
                if let Some((_, _, text)) = stack.last_mut() {
                    text.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Event::GeneralRef(r) => {
                // Only the five predefined entities and character references.
                if let Some((_, _, text)) = stack.last_mut() {
                    let name = String::from_utf8_lossy(&r).into_owned();
                    let c = match name.as_str() {
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "amp" => Some('&'),
                        "quot" => Some('"'),
                        "apos" => Some('\''),
                        n => n
                            .strip_prefix("#x")
                            .and_then(|h| u32::from_str_radix(h, 16).ok())
                            .or_else(|| n.strip_prefix('#').and_then(|d| d.parse().ok()))
                            .and_then(char::from_u32),
                    };
                    if let Some(c) = c {
                        text.push(c);
                    }
                }
            }
            Event::End(_) => {
                let Some((name, obj, text)) = stack.pop() else {
                    break;
                };
                let v = finish(obj, text);
                match stack.last_mut() {
                    Some((_, parent, _)) => add(parent, name, v),
                    None => {
                        let mut m = Map::new();
                        m.insert(name, v);
                        root = Some(Value::Object(m));
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    root.ok_or_else(|| "no root element".to_string())
}

fn value_to_xml(obj: &Value) -> String {
    // XML needs exactly one root element.
    let root: Value = match obj {
        // One key holding one element (not a list, which would make
        // several root elements).
        Value::Object(m) if m.len() == 1 && !m.values().all(Value::is_array) => obj.clone(),
        Value::Object(_) => {
            let mut m = Map::new();
            m.insert("root".into(), obj.clone());
            Value::Object(m)
        }
        Value::Array(_) => {
            let mut inner = Map::new();
            inner.insert("item".into(), obj.clone());
            let mut m = Map::new();
            m.insert("root".into(), Value::Object(inner));
            Value::Object(m)
        }
        other => {
            let mut m = Map::new();
            m.insert("root".into(), other.clone());
            Value::Object(m)
        }
    };
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
    if let Value::Object(m) = &root {
        for (k, v) in m {
            element(&mut out, k, v, 0);
        }
    }
    out
}

fn element(out: &mut String, name: &str, v: &Value, depth: usize) {
    let pad = "\t".repeat(depth);
    match v {
        Value::Array(items) => {
            for it in items {
                element(out, name, it, depth);
            }
        }
        Value::Object(m) => {
            let mut open = format!("{pad}<{name}");
            for (k, a) in m.iter().filter(|(k, _)| k.starts_with('@')) {
                open += &format!(" {}=\"{}\"", &k[1..], esc(&cell(Some(a))));
            }
            let children: Vec<(&String, &Value)> = m
                .iter()
                .filter(|(k, _)| !k.starts_with('@') && *k != "#text")
                .collect();
            let text = m.get("#text").map(|t| esc(&cell(Some(t))));
            if children.is_empty() {
                match text {
                    Some(t) => *out += &format!("{open}>{t}</{name}>\n"),
                    None => *out += &format!("{open}></{name}>\n"),
                }
            } else {
                *out += &format!("{open}>\n");
                if let Some(t) = text {
                    *out += &format!("{pad}\t{t}\n");
                }
                for (k, c) in children {
                    element(out, k, c, depth + 1);
                }
                *out += &format!("{pad}</{name}>\n");
            }
        }
        Value::Null => *out += &format!("{pad}<{name}></{name}>\n"),
        other => *out += &format!("{pad}<{name}>{}</{name}>\n", esc(&cell(Some(other)))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("swift-data-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn roundtrips_between_formats() {
        let d = tmp("round");
        let src = d.join("people.json");
        std::fs::write(&src, r#"{"people": [{"name": "Ana", "age": 31}, {"name": "Bo, Jr.", "age": 7, "tags": ["x"]}]}"#).unwrap();
        let ctx = Ctx::default();
        for f in ["yaml", "toml", "xml", "jsonl", "csv", "xlsx"] {
            let out = super::super::run(
                std::slice::from_ref(&src),
                f,
                &super::super::Params::new(),
                &ctx,
            )
            .unwrap_or_else(|e| panic!("{f}: {e}"));
            assert!(out[0].exists(), "{f}");
        }
        // YAML and TOML read back equal.
        assert_eq!(read(&d.join("people.yaml")).unwrap(), read(&src).unwrap());
        assert_eq!(read(&d.join("people.toml")).unwrap(), read(&src).unwrap());
        // CSV: the one list became rows, the comma got quoted, the list cell is JSON.
        let csv = std::fs::read_to_string(d.join("people.csv")).unwrap();
        assert!(
            csv.starts_with("\u{feff}name,age,tags\r\nAna,31,\r\n\"Bo, Jr.\",7,"),
            "{csv}"
        );
        let back = read(&d.join("people.csv")).unwrap();
        assert_eq!(back[1]["name"], "Bo, Jr.");
        // XML keeps the list as repeated elements.
        let x = read(&d.join("people.xml")).unwrap();
        assert_eq!(x["root"]["people"].as_array().unwrap().len(), 2);
        assert_eq!(x["root"]["people"][1]["name"], "Bo, Jr.");
        // XLSX is a valid zip with the sheet in it.
        let mut z =
            zip::ZipArchive::new(std::fs::File::open(d.join("people.xlsx")).unwrap()).unwrap();
        let mut sheet = String::new();
        std::io::Read::read_to_string(
            &mut z.by_name("xl/worksheets/sheet1.xml").unwrap(),
            &mut sheet,
        )
        .unwrap();
        assert!(sheet.contains("<v>31</v>") && sheet.contains("Bo, Jr."));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn xml_shape_like_xmltodict() {
        let v = xml_to_value(r#"<a x="1"><b>hi &amp; bye</b><b>two</b><c/></a>"#).unwrap();
        assert_eq!(v["a"]["@x"], "1");
        assert_eq!(v["a"]["b"][0], "hi & bye");
        assert_eq!(v["a"]["b"][1], "two");
        assert!(v["a"]["c"].is_null());
    }

    #[test]
    fn toml_refuses_null() {
        let d = tmp("null");
        let src = d.join("n.json");
        std::fs::write(&src, r#"{"a": null}"#).unwrap();
        let err = super::super::run(
            &[src],
            "toml",
            &super::super::Params::new(),
            &Ctx::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("null"));
        // Failed: no output and no tmp file left.
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn csv_parsing() {
        let rows = read_table("a;b\r\n1;\"x;\"\"y\"\"\"\r\n", false);
        assert_eq!(rows[0]["b"], "x;\"y\"");
        assert_eq!(col_name(0), "A");
        assert_eq!(col_name(27), "AB");
    }

    #[test]
    fn odd_csv_headers_lose_nothing() {
        let r = read_table("a,a,,\n1,2,3,\n4,5,6,\n", false);
        let keys: Vec<&str> = r[0].keys().map(String::as_str).collect();
        assert_eq!(keys, ["a", "a (2)", "column 3"]);
        assert_eq!(r[1]["column 3"], "6");
    }
}
