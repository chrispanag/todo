//! Generate the Swift side of our small Codable protocol from the Rust types.
//! Keep this out of production builds. Unsupported field types fail this test.
use std::{fmt::Write, fs};
use syn::{GenericArgument, Item, PathArguments, Type};
use todolist::model::TodoView;

fn camel(name: &str) -> String {
    let mut result = String::new();
    let mut upper = false;
    for c in name.chars() {
        if c == '_' {
            upper = true;
        } else {
            result.push(if upper {
                c.to_ascii_uppercase()
            } else if result.is_empty() {
                c.to_ascii_lowercase()
            } else {
                c
            });
            upper = false;
        }
    }
    result
}

fn swift_type(ty: &Type) -> String {
    if let Type::Reference(r) = ty {
        return swift_type(&r.elem);
    }
    let Type::Path(path) = ty else {
        panic!("unsupported field type")
    };
    let segment = path.path.segments.last().unwrap();
    let inner = || {
        let PathArguments::AngleBracketed(args) = &segment.arguments else {
            panic!()
        };
        let GenericArgument::Type(item) = &args.args[0] else {
            panic!()
        };
        swift_type(item)
    };
    match segment.ident.to_string().as_str() {
        "Option" => format!("{}?", inner()),
        "Vec" | "HashSet" => format!("[{}]", inner()),
        "Box" => inner(),
        "usize" | "isize" | "u64" => "Int".into(),
        "i64" => "Int64".into(),
        "bool" => "Bool".into(),
        "str" | "String" => "String".into(),
        "Uuid" => "UUID".into(),
        "Row" => "Todo".into(),
        "Due" => "Deadline".into(),
        "TodoDraft" => "Draft".into(),
        name => name.into(),
    }
}

fn fields(fields: &syn::Fields) -> Vec<(String, String)> {
    fields
        .iter()
        .map(|field| {
            (
                camel(&field.ident.as_ref().unwrap().to_string()),
                swift_type(&field.ty),
            )
        })
        .collect()
}

fn structure(out: &mut String, item: syn::ItemStruct) {
    let (name, traits) = match item.ident.to_string().as_str() {
        "Row" => ("Todo", "Identifiable, Decodable, Equatable"),
        "Due" => ("Deadline", "Decodable, Equatable"),
        "Snippet" => ("Snippet", "Decodable, Equatable"),
        "Subtask" => ("Subtask", "Codable, Equatable"),
        "DraftOrigin" => ("DraftOrigin", "Codable, Equatable"),
        "TodoDraft" => ("Draft", "Identifiable, Codable, Equatable"),
        "Star" => ("Star", "Decodable, Equatable"),
        "SkyDay" => ("SkyDay", "Decodable, Equatable"),
        "Snapshot" => ("Snapshot", "Decodable"),
        "Settings" => ("Settings", "Decodable"),
        "Credit" => ("Credit", "Decodable"),
        "DraftStatus" => ("DraftStatus", "Decodable"),
        _ => return,
    };
    writeln!(out, "\nstruct {name}: {traits} {{").unwrap();
    let fields = fields(&item.fields);
    for (field, ty) in &fields {
        let binding = if matches!(name, "Draft" | "Subtask" | "Snapshot") {
            "var"
        } else {
            "let"
        };
        let ty = if name == "Draft" && field == "subtasks" {
            "[Child]"
        } else {
            ty
        };
        let default = match (name, field.as_str(), ty) {
            ("Draft", "newSubtask", _) => " = \"\"",
            ("Draft", "promote", _) | ("Subtask", "done", _) => " = false",
            ("Snapshot", _, "Bool") => " = false",
            ("Snapshot", _, "Int") => " = 0",
            ("Snapshot", _, "TodoView") => " = .personal",
            ("Snapshot", _, "[Todo]" | "[UUID]" | "[SkyDay]") => " = []",
            _ => "",
        };
        writeln!(out, "    {binding} {field}: {ty}{default}").unwrap();
    }
    if name == "Draft" {
        let keys = fields
            .iter()
            .map(|(key, _)| key.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(out, "    let id = UUID()\n    private enum CodingKeys: CodingKey {{\n        case {keys}\n    }}").unwrap();
    }
    out.push_str("}\n");
}

fn enumeration(out: &mut String, item: syn::ItemEnum) {
    let name = item.ident.to_string();
    let traits = match name.as_str() {
        "Action" => "Encodable",
        "TodoView" => "String, Codable, CaseIterable, Sendable",
        "Urgency" => "String, Decodable",
        _ => return,
    };
    writeln!(out, "\nenum {name}: {traits} {{").unwrap();
    for variant in item.variants {
        let raw = variant.ident.to_string();
        let mut case = camel(&raw);
        if name != "Action" {
            write!(case, " = \"{raw}\"").unwrap();
        } else if !variant.fields.is_empty() {
            let args = fields(&variant.fields)
                .into_iter()
                .map(|(field, ty)| {
                    let default = match field.as_str() {
                        "asNew" => " = false",
                        "visible" => " = nil",
                        _ => "",
                    };
                    format!("{field}: {ty}{default}")
                })
                .collect::<Vec<_>>()
                .join(", ");
            write!(case, "({args})").unwrap();
        }
        writeln!(out, "    case {case}").unwrap();
    }
    if name == "TodoView" {
        out.push_str("\n    var other: TodoView {\n        switch self {\n");
        for view in [TodoView::Personal, TodoView::Work] {
            writeln!(
                out,
                "        case .{}: .{}",
                camel(view.name()),
                camel(view.other().name())
            )
            .unwrap();
        }
        out.push_str("        }\n    }\n");
    }
    out.push_str("}\n");
}

#[test]
fn swift_contract() {
    let mut out =
        String::from("// Generated by UPDATE_SWIFT=1 cargo test --test swift\nimport Foundation\n");
    for source in [
        "src/model.rs",
        "src/model/outline.rs",
        "src/model/draft.rs",
        "src/storage/sky.rs",
        "src/ios.rs",
    ] {
        for item in syn::parse_file(&fs::read_to_string(source).unwrap())
            .unwrap()
            .items
        {
            match item {
                Item::Enum(e) => enumeration(&mut out, e),
                Item::Struct(s) => structure(&mut out, s),
                _ => {}
            }
        }
    }
    let path = "ios/Todos/Contract.swift";
    if std::env::var("UPDATE_SWIFT").as_deref() == Ok("1") {
        fs::write(path, &out).unwrap();
    }
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        out,
        "Run UPDATE_SWIFT=1 cargo test --test swift"
    );
}
