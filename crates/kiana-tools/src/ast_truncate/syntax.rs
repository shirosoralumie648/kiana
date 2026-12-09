use std::ops::ControlFlow;
use std::path::Path;
use std::time::{Duration, Instant};

use tree_sitter::{Language, Node, ParseOptions, Parser, Tree};

use super::MAX_BLOCK_DEPTH;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Syntax {
    Rust,
    TypeScript,
    Tsx,
    JavaScript,
    Python,
}

impl Syntax {
    pub(super) fn for_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "rs" => Some(Self::Rust),
            "ts" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            "js" => Some(Self::JavaScript),
            "py" => Some(Self::Python),
            _ => None,
        }
    }

    pub(super) fn parse(self, source: &str, time_limit: Option<Duration>) -> Option<Tree> {
        let language = match self {
            Self::Rust => tree_sitter_rust::LANGUAGE,
            Self::TypeScript | Self::JavaScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX,
            Self::Python => tree_sitter_python::LANGUAGE,
        };
        let deadline = time_limit.map(|limit| Instant::now() + limit);
        parse(language.into(), source, deadline).or_else(|| {
            (self == Self::JavaScript)
                .then(|| {
                    parse(
                        tree_sitter_typescript::LANGUAGE_TSX.into(),
                        source,
                        deadline,
                    )
                })
                .flatten()
        })
    }

    pub(super) fn omission(self, lines: usize) -> String {
        match self {
            Self::Python => format!("# ... {lines} lines omitted ..."),
            _ => format!("/* ... {lines} lines omitted ... */"),
        }
    }

    pub(super) fn declaration(self, node: Node<'_>) -> bool {
        let kind = node.kind();
        match self {
            Self::Rust => matches!(
                kind,
                "use_declaration"
                    | "function_item"
                    | "function_signature_item"
                    | "struct_item"
                    | "enum_item"
                    | "union_item"
                    | "trait_item"
                    | "impl_item"
                    | "mod_item"
                    | "foreign_mod_item"
                    | "type_item"
                    | "const_item"
                    | "static_item"
            ),
            Self::Python => matches!(
                kind,
                "function_definition"
                    | "class_definition"
                    | "decorated_definition"
                    | "import_statement"
                    | "import_from_statement"
                    | "future_import_statement"
                    | "type_alias_statement"
            ),
            _ => matches!(
                kind,
                "import_statement"
                    | "export_statement"
                    | "ambient_declaration"
                    | "function_declaration"
                    | "function_signature"
                    | "generator_function_declaration"
                    | "class_declaration"
                    | "abstract_class_declaration"
                    | "interface_declaration"
                    | "enum_declaration"
                    | "type_alias_declaration"
                    | "internal_module"
                    | "lexical_declaration"
                    | "variable_declaration"
                    | "method_definition"
                    | "method_signature"
                    | "public_field_definition"
            ),
        }
    }
}

fn parse(language: Language, source: &str, deadline: Option<Instant>) -> Option<Tree> {
    let mut parser = Parser::new();
    parser.set_language(&language).ok()?;
    let mut time_limit = |_: &tree_sitter::ParseState| {
        if deadline.is_none_or(|at| Instant::now() < at) {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    };
    let options = deadline.map(|_| ParseOptions::new().progress_callback(&mut time_limit));
    let tree = parser.parse_with_options(
        &mut |offset, _| source.as_bytes().get(offset..).unwrap_or_default(),
        None,
        options,
    )?;
    (!tree.root_node().has_error()).then_some(tree)
}

pub(super) fn body_of(node: Node<'_>) -> Option<Node<'_>> {
    let mut declaration = node;
    // Exported TypeScript and decorated Python functions wrap the declaration.
    for _ in 0..MAX_BLOCK_DEPTH {
        if let Some(body) = declaration.child_by_field_name("body") {
            return Some(body);
        }
        declaration = match declaration.kind() {
            "export_statement" => declaration
                .child_by_field_name("declaration")
                .or_else(|| declaration.child_by_field_name("value"))?,
            "decorated_definition" => declaration.child_by_field_name("definition")?,
            "ambient_declaration" => declaration.named_child(0)?,
            "lexical_declaration" | "variable_declaration"
                if declaration.named_child_count() == 1 =>
            {
                let value = declaration.named_child(0)?.child_by_field_name("value")?;
                if !matches!(
                    value.kind(),
                    "arrow_function" | "function_expression" | "generator_function" | "class"
                ) {
                    return None;
                }
                value
            }
            "public_field_definition" => declaration
                .child_by_field_name("value")
                .filter(|value| value.kind() == "arrow_function")?,
            _ => return None,
        };
    }
    None
}
