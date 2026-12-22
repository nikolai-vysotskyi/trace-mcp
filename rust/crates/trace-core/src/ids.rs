/// Canonical symbol id: `{relativePath}::{name}#{kind}`.
///
/// Mirrors `makeSymbolId()` in `src/indexer/plugins/language/*/helpers.ts`.
pub fn make_symbol_id(path: &str, name: &str, kind: &str) -> String {
    format!("{path}::{name}#{kind}")
}

/// Symbol id for a member nested under a parent symbol (class method,
/// enum case, ...): `{relativePath}::{parentName}::{name}#{kind}`.
pub fn make_member_symbol_id(path: &str, parent_name: &str, name: &str, kind: &str) -> String {
    format!("{path}::{parent_name}::{name}#{kind}")
}

/// Synthetic id used by the nested-outline expansion of `get_outline`.
pub fn nested_symbol_id(parent_symbol_id: &str, line: i64) -> String {
    format!("{parent_symbol_id}::nested@{line}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_symbol_ids() {
        assert_eq!(
            make_symbol_id("src/a.ts", "foo", "function"),
            "src/a.ts::foo#function"
        );
        assert_eq!(
            make_member_symbol_id("src/a.ts", "Bar", "baz", "method"),
            "src/a.ts::Bar::baz#method"
        );
        assert_eq!(nested_symbol_id("a::b#class", 12), "a::b#class::nested@12");
    }
}
