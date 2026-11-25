//! Joins over stored documents, written with paths, stay linear: the
//! evaluator answers the inner path from a lookup table although the
//! path index gives its nodes.
#![allow(clippy::unwrap_used)]

use urdr_engine::{CancelToken, DocumentRef, Engine, QueryRequest, Session, StoreMode};

const PEOPLE: usize = 6000;

/// People, and one auction for each of them and one more for every
/// third.
fn site() -> String {
    let mut xml = String::from("<site><people>");
    for i in 0..PEOPLE {
        xml.push_str(&format!(
            "<person id='person{i}'><name>N{i}</name></person>"
        ));
    }
    xml.push_str("</people><closed_auctions>");
    for i in 0..PEOPLE {
        xml.push_str(&format!(
            "<closed_auction><buyer person='person{i}'/></closed_auction>"
        ));
        if i % 3 == 0 {
            xml.push_str(&format!(
                "<closed_auction><buyer person='person{i}'/></closed_auction>"
            ));
        }
    }
    xml.push_str("</closed_auctions></site>");
    xml
}

fn run(session: &Session, query: &str, context: Option<&str>) -> String {
    let request = QueryRequest {
        query: query.into(),
        context: context.map(|path| DocumentRef {
            database: "d".into(),
            path: path.into(),
        }),
        ..QueryRequest::default()
    };
    session
        .execute(&request, &CancelToken::new())
        .unwrap()
        .map(|i| String::from_utf8(i.unwrap().data.to_vec()).unwrap())
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn path_joins_over_stored_documents_stay_linear() {
    let dir = tempfile::tempdir().unwrap();
    let session = Engine::open(dir.path(), admin_only())
        .unwrap()
        .session("admin");
    session.create_database("d").unwrap();
    session.create_collection("d", "c").unwrap();
    session
        .store_document("d", "c/site.xml", StoreMode::Create, site().into_bytes())
        .unwrap();
    // Step by step, each of these compares 6 000 people with 8 000
    // auctions: 48 million comparisons, which take minutes.
    let total = (PEOPLE + PEOPLE.div_ceil(3)).to_string();
    for (query, context) in [
        (
            "sum(for $p in /site/people/person
                 return count(/site/closed_auctions/closed_auction[buyer/@person = $p/@id]))",
            Some("c/site.xml"),
        ),
        (
            "sum(for $p in /site/people/person
                 let $a := for $t in /site/closed_auctions/closed_auction
                           where $t/buyer/@person = $p/@id return $t
                 return count($a))",
            Some("c/site.xml"),
        ),
        (
            "sum(for $p in //person return count(//closed_auction[buyer/@person = $p/@id]))",
            Some("c/site.xml"),
        ),
        (
            "sum(for $p in collection('d/c')//person
                 return count(collection('d/c')//closed_auction[buyer/@person = $p/@id]))",
            None,
        ),
        (
            "sum(for $p in doc('d/c/site.xml')/site/people/person
                 return count(doc('d/c/site.xml')/site/closed_auctions/closed_auction
                                [buyer/@person = $p/@id]))",
            None,
        ),
    ] {
        assert_eq!(run(&session, query, context), total, "{query}");
    }
}

fn admin_only() -> std::sync::Arc<urdr_engine::AccessControl> {
    let admin = urdr_engine::ScramCredential::new("admin password", 4096).unwrap();
    std::sync::Arc::new(urdr_engine::AccessControl::in_memory(admin))
}
