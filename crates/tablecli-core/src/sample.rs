//! A collection's fields as a sample of its documents shows them
//! (MongoDB): each field's path, the types it has and how often, and the
//! share of documents that have it, as Compass's schema view shows them.
//!
//! The server does the counting ([`crate::mongo::fields_statement`]): it
//! answers one row per path and type, with the number of sampled documents
//! in which the field has that type. [`Sample::from_rows`] turns those
//! rows into fields; the structure page (`I`) and the catalog read the
//! same rows, through any connection, a plugin's included.

/// What separates the names of a path in the sample's rows: a field's name
/// can hold a `.` but never a NUL.
pub const PATH_SEPARATOR: char = '\0';

/// The most fields a sample lists: past it, the least common are left out
/// and counted ([`Sample::left_out`]), so that a collection whose
/// documents share no field doesn't list a field per document.
pub const MAX_FIELDS: usize = 200;

/// What a sample of a collection's documents shows of its fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sample {
    /// Documents sampled.
    pub documents: u64,
    /// Documents in the collection, as its own estimate says, when known.
    pub estimate: Option<u64>,
    /// The fields, `_id` first, then by path: a nested field follows the
    /// field that holds it.
    pub fields: Vec<SampledField>,
    /// Fields left out past [`MAX_FIELDS`] (the least common).
    pub left_out: usize,
    /// The most documents any field left out is in.
    pub left_out_documents: u64,
}

/// One field of a [`Sample`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SampledField {
    /// Its path, one name per level: `["customer", "name"]`. A field of
    /// the documents in an array is under the array's name
    /// (`["items", "sku"]`), as a query names it.
    pub path: Vec<String>,
    /// Sampled documents that have it.
    pub documents: u64,
    /// Its types as `$type` names them (`string`, `int`, `object`,
    /// `array`, …) and the documents in which it has each, most common
    /// first. A field of the documents in an array can have several in
    /// one document.
    pub types: Vec<(String, u64)>,
    /// For an array: the types of its elements and the documents whose
    /// array holds one of each, most common first.
    pub elements: Vec<(String, u64)>,
    /// For an array: documents whose array holds at least one element.
    pub with_elements: u64,
}

impl SampledField {
    /// Its path as a query writes it: `customer.name`.
    pub fn name(&self) -> String {
        self.path.join(".")
    }

    /// Its last name: `name` for `customer.name`.
    pub fn leaf(&self) -> &str {
        self.path.last().map_or("", String::as_str)
    }

    /// Its type in a word: the only one it has besides null, else `mixed`
    /// (`null` when it is only ever null).
    pub fn type_label(&self) -> &str {
        let mut kinds = self.types.iter().filter(|(t, _)| t != "null");
        match (kinds.next(), kinds.next()) {
            (Some((t, _)), None) => t,
            (Some(_), Some(_)) => "mixed",
            (None, _) => self.types.first().map_or("", |(t, _)| t.as_str()),
        }
    }
}

impl Sample {
    /// The fields from the sample's rows: (path, type, documents), the
    /// path's names joined by [`PATH_SEPARATOR`]. The type is a `$type`
    /// name, `""` for the documents that have the field at all, `"[]x"`
    /// for an array's elements of type `x` and `"[]"` for the documents
    /// whose array has elements; the row `("", "#", n)` says how many
    /// documents were sampled.
    pub fn from_rows(rows: impl IntoIterator<Item = (String, String, u64)>) -> Self {
        let mut documents = 0;
        let mut fields: Vec<SampledField> = Vec::new();
        let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for (path, kind, n) in rows {
            if path.is_empty() && kind == "#" {
                documents = n;
                continue;
            }
            let i = *index.entry(path.clone()).or_insert_with(|| {
                fields.push(SampledField {
                    path: path.split(PATH_SEPARATOR).map(str::to_owned).collect(),
                    ..SampledField::default()
                });
                fields.len() - 1
            });
            let field = &mut fields[i];
            match kind.strip_prefix("[]") {
                Some("") => field.with_elements = n,
                Some(element) => field.elements.push((element.to_owned(), n)),
                None if kind.is_empty() => field.documents = n,
                None => field.types.push((kind, n)),
            }
        }
        for f in &mut fields {
            f.types
                .sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            f.elements
                .sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        }
        // The most common first; a field is in no more documents than the
        // one holding it, so a nested field never stays without its parent.
        fields.sort_by(|a, b| {
            b.documents
                .cmp(&a.documents)
                .then_with(|| a.path.len().cmp(&b.path.len()))
                .then_with(|| a.path.cmp(&b.path))
        });
        let (mut left_out, mut left_out_documents) = (0, 0);
        if fields.len() > MAX_FIELDS {
            left_out = fields.len() - MAX_FIELDS;
            left_out_documents = fields[MAX_FIELDS].documents;
            fields.truncate(MAX_FIELDS);
        }
        fields.sort_by(|a, b| {
            let id = |f: &SampledField| f.path.first().is_none_or(|n| n != "_id");
            id(a).cmp(&id(b)).then_with(|| a.path.cmp(&b.path))
        });
        Self {
            documents,
            estimate: None,
            fields,
            left_out,
            left_out_documents,
        }
    }

    /// The fields at the top level of the documents.
    pub fn top_level(&self) -> impl Iterator<Item = &SampledField> {
        self.fields.iter().filter(|f| f.path.len() == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(list: &[(&str, &str, u64)]) -> Vec<(String, String, u64)> {
        list.iter()
            .map(|(p, t, n)| (p.replace('.', "\0"), (*t).to_owned(), *n))
            .collect()
    }

    #[test]
    fn rows_become_fields() {
        let s = Sample::from_rows(rows(&[
            ("tags", "[]string", 40),
            ("", "#", 50),
            ("status", "", 50),
            ("status", "int", 12),
            ("status", "string", 38),
            ("_id", "int", 50),
            ("_id", "", 50),
            ("customer.name", "", 45),
            ("customer.name", "string", 45),
            ("customer", "object", 50),
            ("customer", "", 50),
            ("tags", "", 40),
            ("tags", "array", 40),
            ("tags", "[]", 40),
            ("tags", "[]int", 20),
            ("note", "", 16),
            ("note", "null", 16),
        ]));
        assert_eq!(s.documents, 50);
        let names: Vec<String> = s.fields.iter().map(SampledField::name).collect();
        assert_eq!(
            names,
            ["_id", "customer", "customer.name", "note", "status", "tags"]
        );
        let status = &s.fields[4];
        assert_eq!(status.documents, 50);
        assert_eq!(
            status.types,
            [("string".to_owned(), 38), ("int".to_owned(), 12)]
        );
        assert_eq!(status.type_label(), "mixed");
        let tags = &s.fields[5];
        assert_eq!(tags.type_label(), "array");
        assert_eq!(tags.with_elements, 40);
        assert_eq!(
            tags.elements,
            [("string".to_owned(), 40), ("int".to_owned(), 20)]
        );
        assert_eq!(s.fields[3].type_label(), "null");
        assert_eq!(
            s.top_level().map(SampledField::leaf).collect::<Vec<_>>(),
            ["_id", "customer", "note", "status", "tags"]
        );
        assert_eq!(s.left_out, 0);
    }

    /// A field whose name holds a dot is one field, not a nested one.
    #[test]
    fn a_dot_in_a_name_is_not_a_level() {
        let s = Sample::from_rows(vec![
            ("a.b".to_owned(), String::new(), 1),
            ("a.b".to_owned(), "int".to_owned(), 1),
        ]);
        assert_eq!(s.fields[0].path, ["a.b"]);
        assert_eq!(s.top_level().count(), 1);
    }

    /// Documents that share no field: the most common fields are kept,
    /// the rest counted.
    #[test]
    fn past_the_most_fields_the_rarest_are_counted() {
        let mut list = vec![("".to_owned(), "#".to_owned(), 1000)];
        list.push(("_id".to_owned(), String::new(), 1000));
        list.push(("_id".to_owned(), "objectId".to_owned(), 1000));
        for i in 0..1000 {
            let n = if i < 10 { 5 } else { 1 };
            list.push((format!("f{i:04}"), String::new(), n));
            list.push((format!("f{i:04}"), "int".to_owned(), n));
        }
        let s = Sample::from_rows(list);
        assert_eq!(s.fields.len(), MAX_FIELDS);
        assert_eq!(s.fields[0].name(), "_id");
        assert_eq!(s.fields[1].name(), "f0000");
        assert_eq!(s.fields[1].documents, 5);
        assert_eq!(s.left_out, 1001 - MAX_FIELDS);
        assert_eq!(s.left_out_documents, 1);
    }

    #[test]
    fn an_empty_sample_has_no_fields() {
        let s = Sample::from_rows(Vec::new());
        assert_eq!((s.documents, s.fields.len()), (0, 0));
    }
}
