//! The turns of a loop on several threads (`DynamicContext::cores`,
//! decision `query-cores`): a query gives the same items, writes the
//! same traces in the same order and fails with the same error whether
//! one thread runs it or four, at every run.
//!
//! Every query is run with one thread, which runs each turn in place,
//! and with two and four threads, both with the evaluator's own measure
//! of when threads are worth starting and with threads started for every
//! loop (`DynamicContext::cores_from`), so that turns run apart even
//! where they are short.

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

use urdr_xdm::{NodeHandle, Sequence};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{
    AvailableDocuments, DynamicContext, DynamicError, Interrupt, SharedCores, TraceSink,
    evaluate_to_sequence,
};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

/// What `fn:trace` wrote, in order.
#[derive(Debug, Default)]
struct Traces(Mutex<Vec<String>>);

impl TraceSink for Traces {
    fn trace(&self, label: &str, value: &Sequence) {
        let value = serialize(value, &Params::for_method(Method::Adaptive)).unwrap();
        self.0.lock().unwrap().push(format!("{label}: {value}"));
    }
}

/// What a run gave: its result or its error's code, and its traces.
type Outcome = (Result<String, String>, Vec<String>);

/// How a query is run: on how many threads, and from how much work on
/// threads are started.
type Way = (Option<usize>, Option<u64>);

fn outcome_with(q: &str, way: Way, mut dc: DynamicContext) -> Outcome {
    let mut ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    ctx.update = true;
    let module = analyze_query(q, &ctx, &NoModules).unwrap_or_else(|e| panic!("{q}: {e:?}"));
    let plan = lower(&module).unwrap_or_else(|e| panic!("{q}: {e:?}"));
    let traces = Arc::new(Traces::default());
    dc.cores = way.0.and_then(NonZeroUsize::new);
    dc.cores_from = way.1;
    dc.trace = Some(Arc::clone(&traces) as Arc<dyn TraceSink>);
    let result = evaluate_to_sequence(&plan, &dc)
        .map(|items| {
            names_from_one(&serialize(&items, &Params::for_method(Method::Adaptive)).unwrap())
        })
        .map_err(|e: DynamicError| e.code.to_owned());
    let written = traces.0.lock().unwrap().clone();
    (result, written)
}

/// `text` with the first number of every name `fn:generate-id` gave a
/// node of a tree with a place (`d7p2p0n0`) replaced by `0`. That number
/// is how many trees the process had made before the outermost divided
/// loop began, which the other tests of this process change; the
/// numbers after it say where in the query the tree was made.
fn names_from_one(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('d') {
        let (before, name) = rest.split_at(at + 1);
        out.push_str(before);
        let digits = name.len() - name.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let boundary = !before[..at].ends_with(|c: char| c.is_ascii_alphanumeric());
        if boundary && digits > 0 && name[digits..].starts_with('p') {
            out.push('0');
            rest = &name[digits..];
        } else {
            rest = name;
        }
    }
    out.push_str(rest);
    out
}

fn outcome(q: &str, way: Way) -> Outcome {
    outcome_with(q, way, DynamicContext::default())
}

/// The ways a query is run on more than one thread.
const WAYS: [Way; 4] = [
    (Some(2), Some(0)),
    (Some(4), Some(0)),
    (Some(4), None),
    (Some(3), Some(64)),
];

/// The outcome of `q`, which must be the same on one thread and on
/// several, three times over.
fn same_on_every_thread(q: &str) -> Outcome {
    let one = outcome(q, (Some(1), None));
    for round in 0..3 {
        for way in WAYS {
            assert_eq!(outcome(q, way), one, "{way:?}, round {round}: {q}");
        }
    }
    one
}

/// [`same_on_every_thread`] for a query that does not look at the names
/// or the order of the trees it builds: its outcome is also the one a
/// run without the option has.
fn same_as_ever(q: &str) -> Outcome {
    let one = same_on_every_thread(q);
    assert_eq!(outcome(q, (None, None)), one, "without the option: {q}");
    one
}

/// Work for a turn that makes its loop worth dividing by the
/// evaluator's own measure: a sum the turn computes with a few hundred
/// steps.
const WORK: &str = "sum(for $i in 1 to 300 return $i mod 7)";

#[test]
fn a_loop_gives_its_items_in_the_order_of_its_turns() {
    let q = format!(
        "declare function local:each($s) {{
           for $x at $p in $s return <t n='{{$x}}' p='{{$p}}'>{{ {WORK} + $x }}</t>
         }};
         <all>{{ local:each(1 to 60) }}</all>"
    );
    let (result, _) = same_as_ever(&q);
    let result = result.unwrap();
    assert!(result.contains("<t n=\"60\" p=\"60\">"), "{result}");
    // The value of a loop that is not built into a node.
    let q = format!(
        "declare function local:each($s) {{ for $x in $s return {WORK} + $x }};
         (sum(local:each(1 to 60)), count(local:each(1 to 7)), local:each(3 to 5))"
    );
    let (result, _) = same_as_ever(&q);
    result.unwrap();
}

#[test]
fn traces_are_written_in_the_order_of_the_turns() {
    let q = format!(
        "declare function local:each($s) {{
           for $x in $s return (trace($x, 'before'), {WORK}, trace($x * 2, 'after'))
         }};
         count(local:each(1 to 40))"
    );
    let (result, traces) = same_as_ever(&q);
    assert_eq!(result.unwrap(), "120");
    assert_eq!(traces.len(), 80);
    assert_eq!(traces[0], "before: 1");
    assert_eq!(traces[1], "after: 2");
    assert_eq!(traces[79], "after: 80");
}

#[test]
fn the_error_of_the_earlier_turn_is_raised() {
    // Turns 13 and 31 fail. One thread fails in turn 13 and never
    // begins turn 14: so nothing later is written.
    let q = format!(
        "declare function local:each($s) {{
           for $x in $s return (
             trace($x, 'turn')[. lt 0], {WORK}[. lt 0],
             if ($x = 31) then xs:integer('later')
             else if ($x = 13) then 1 div 0
             else $x)
         }};
         local:each(1 to 40)"
    );
    let (result, traces) = same_as_ever(&q);
    assert_eq!(result.unwrap_err(), "FOAR0001");
    assert_eq!(traces.len(), 13);
    assert_eq!(traces[12], "turn: 13");
}

#[test]
fn an_error_of_the_taker_is_raised_where_one_thread_raises_it() {
    // The attribute turn 20 gives comes after the elements of the turns
    // before it: XQTY0024, and the turns after it are never asked.
    let q = format!(
        "declare function local:each($s) {{
           for $x in $s return (
             trace($x, 'turn')[. lt 0], {WORK}[. lt 0],
             if ($x = 20) then attribute late {{ $x }} else <t>{{ $x }}</t>)
         }};
         <all>{{ local:each(1 to 40) }}</all>"
    );
    let (result, traces) = same_as_ever(&q);
    assert_eq!(result.unwrap_err(), "XQTY0024");
    assert_eq!(traces.len(), 20);
    // An error a turn raises can be caught around the loop, and the
    // query goes on.
    let q = format!(
        "declare function local:each($s) {{
           for $x in $s return (trace($x, 'turn')[. lt 0], {WORK}[. lt 0],
             if ($x = 9) then error(xs:QName('local:nine')) else $x)
         }};
         (try {{ local:each(1 to 30) }} catch * {{ 'caught' }}, sum(local:each(1 to 8)))"
    );
    let (result, traces) = same_as_ever(&q);
    assert_eq!(result.unwrap(), "\"caught\"\n36");
    assert_eq!(traces.len(), 9 + 8);
}

#[test]
fn a_taker_that_has_enough_stops_the_loop_where_it_would() {
    // The third item is the first of turn 2: the second turn's first
    // trace is written and nothing after it.
    let q = format!(
        "declare function local:third($s) {{
           (for $x in $s
            return (trace($x, 'a')[. lt 0], $x, {WORK}[. lt 0], trace($x, 'b')[. lt 0], -$x))[3]
         }};
         local:third(1 to 40)"
    );
    let (result, traces) = same_as_ever(&q);
    assert_eq!(result.unwrap(), "2");
    assert_eq!(traces, ["a: 1", "b: 1", "a: 2"]);
    let q = format!(
        "declare function local:any($s) {{
           exists(for $x in $s return (trace($x, 'a')[. lt 0], {WORK}[. lt 0], $x[. ge 5]))
         }};
         declare function local:first($s) {{
           head(for $x in $s return (trace($x, 'a')[. lt 0], {WORK}[. lt 0], $x[. ge 5]))
         }};
         (local:any(1 to 40), local:first(1 to 40))"
    );
    let (result, traces) = same_as_ever(&q);
    assert_eq!(result.unwrap(), "true()\n5");
    assert_eq!(traces.len(), 10);
}

#[test]
fn nodes_are_named_and_ordered_the_same_on_every_thread() {
    // Each turn makes trees of its own and looks at their names and at
    // their order among the trees of the other turns.
    let q = format!(
        "declare function local:each($s) {{
           for $x in $s
           let $a := <a n='{{$x}}'/>, $b := <b>{{ {WORK} }}</b>
           return <t id='{{ generate-id($a) }}' first='{{ $a << $b }}'>{{ $a, $b }}</t>
         }};
         let $all := local:each(1 to 30)
         let $made := for $t in $all return <u/>
         return (
           $all/@id/string(),
           string-join(for $t in ($all | reverse($all)) return $t/a/@n, ' '),
           every $i in 2 to 30 satisfies $all[$i - 1] << $all[$i],
           count(distinct-values(($all ! generate-id(.), $made ! generate-id(.)))))"
    );
    let (result, _) = same_on_every_thread(&q);
    let result = result.unwrap();
    assert!(result.ends_with("true()\n60"), "{result}");
}

#[test]
fn a_global_variable_is_computed_by_the_turn_one_thread_computes_it_in() {
    // Turn 1 does not read the variable and turn 2 is the first that
    // does: its trace comes after turn 2's own first trace, once, and
    // every turn sees the same node.
    let q = format!(
        "declare variable $g := trace(<g/>, 'computed');
         declare function local:each($s) {{
           for $x in $s return (
             trace($x, 'turn')[. lt 0], {WORK}[. lt 0],
             if ($x = 1) then 'none' else generate-id($g))
         }};
         let $ids := local:each(1 to 30)
         return (count(distinct-values($ids)), $ids[2] = generate-id($g), $ids[2])"
    );
    let (result, traces) = same_on_every_thread(&q);
    let result = result.unwrap();
    assert!(result.starts_with("2\ntrue()\n"), "{result}");
    assert_eq!(traces.len(), 31);
    assert_eq!(traces[..2], ["turn: 1", "turn: 2"]);
    assert!(traces[2].starts_with("computed: ") && traces[2].ends_with("<g/>"));
    assert_eq!(traces[3], "turn: 3");
}

#[test]
fn a_loop_inside_a_turn_is_divided_too() {
    let q = format!(
        "declare function local:inner($x, $s) {{
           for $y in $s return (trace($x * 100 + $y, 'in')[. lt 0], <i>{{ {WORK}[. lt 0], $x * $y }}</i>)
         }};
         declare function local:outer($s) {{
           for $x in $s return <o n='{{$x}}'>{{ local:inner($x, 1 to 12) }}</o>
         }};
         <all>{{ local:outer(1 to 9) }}</all>"
    );
    let (result, traces) = same_as_ever(&q);
    assert!(result.unwrap().contains("<i>108</i></o></all>"));
    assert_eq!(traces.len(), 9 * 12);
    assert_eq!(traces[13], "in: 202");
    // A value that goes through two loops before anything takes it.
    let q = format!(
        "declare function local:inner($x, $s) {{ for $y in $s return ({WORK}[. lt 0], $x * $y) }};
         declare function local:outer($s) {{ for $x in $s return local:inner($x, 1 to 12) }};
         (sum(local:outer(1 to 9)), (local:outer(1 to 9))[100], count(local:outer(1 to 3)))"
    );
    let (result, _) = same_as_ever(&q);
    assert_eq!(result.unwrap(), "3510\n36\n36");
}

#[test]
fn a_turn_that_gives_a_great_many_items_is_taken_in_parts() {
    let q = "declare function local:each($s) { for $x in $s return (1 to 5000) ! ($x * .) };
             (count(local:each(1 to 6)), (local:each(1 to 6))[29999], sum(local:each(1 to 3)))";
    let (result, _) = same_as_ever(q);
    assert_eq!(result.unwrap(), "30000\n29994\n75015000");
}

#[test]
fn the_type_of_an_item_is_checked_in_its_turn() {
    let q = format!(
        "declare function local:each($s) {{
           for $x as xs:integer at $p in $s return (trace($p, 'turn')[. lt 0], {WORK}[. lt 0], $x)
         }};
         local:each((1 to 10, 'eleven', 12 to 20))"
    );
    let (result, traces) = same_as_ever(&q);
    assert_eq!(result.unwrap_err(), "XPTY0004");
    assert_eq!(traces.len(), 10);
}

#[test]
fn the_updates_of_the_turns_are_applied_in_their_order() {
    let q = format!(
        "declare updating function local:fill($into, $s) {{
           for $x in $s return insert node <i n='{{ $x }}'>{{ {WORK}[. lt 0] }}</i> as last into $into
         }};
         copy $c := <c/> modify local:fill($c, 1 to 30) return string-join($c/i/@n, ' ')"
    );
    let (result, _) = same_as_ever(&q);
    let expected: Vec<String> = (1..=30).map(|n| n.to_string()).collect();
    assert_eq!(result.unwrap(), format!("\"{}\"", expected.join(" ")));
}

#[test]
fn calls_nest_as_deeply_in_a_turn_as_on_one_thread() {
    // 150 levels inside each turn, 30 above the loop: within the 200 a
    // thread counts. 180 inside are too many, on every thread alike.
    let q = |inside: u32| {
        format!(
            "declare function local:down($n) {{ if ($n = 0) then 0 else 1 + local:down($n - 1) }};
             declare function local:each($s) {{ for $x in $s return local:down({inside}) + $x }};
             declare function local:above($n) {{
               if ($n = 0) then sum(local:each(1 to 12)) else local:above($n - 1)
             }};
             local:above(30)"
        )
    };
    let on_a_big_stack = |q: String| {
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(move || same_as_ever(&q).0)
            .unwrap()
            .join()
            .unwrap()
    };
    assert_eq!(on_a_big_stack(q(150)).unwrap(), "1878");
    assert_eq!(on_a_big_stack(q(180)).unwrap_err(), "LIMT0002");
}

/// Gives one document and remembers which threads asked for it.
#[derive(Debug)]
struct Asked {
    doc: urdr_xdm::SentNode,
    by: Mutex<Vec<std::thread::ThreadId>>,
}

impl AvailableDocuments for Asked {
    fn doc(&self, _uri: &str) -> Result<NodeHandle, DynamicError> {
        let here = std::thread::current().id();
        let calls = {
            let mut by = self.by.lock().unwrap();
            by.push(here);
            by.len()
        };
        // The first calls stay a moment for another thread to ask too,
        // as `Readers` does: a helper that was just started may not be
        // given a core at once where all of them are busy, as on
        // Windows when the other tests run.
        if calls <= 16 {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(25);
            while std::time::Instant::now() < until
                && self.by.lock().unwrap().iter().all(|id| *id == here)
            {
                std::thread::yield_now();
            }
        }
        Ok(self.doc.to_local())
    }

    fn collection(&self, _uri: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError> {
        Ok(Vec::new())
    }

    fn uri_collection(&self, _uri: Option<&str>) -> Result<Vec<String>, DynamicError> {
        Ok(Vec::new())
    }
}

#[test]
fn turns_run_on_other_threads_and_ask_the_host_in_their_order() {
    let doc = match evaluate_to_sequence(
        &lower(
            &analyze_query(
                "document { <d>7</d> }",
                &StaticContext::new(Language::XQuery, Version::V3_1),
                &NoModules,
            )
            .unwrap(),
        )
        .unwrap(),
        &DynamicContext::default(),
    )
    .unwrap()
    .as_slice()
    {
        [urdr_xdm::Item::Node(n)] => n.clone(),
        other => panic!("{other:?}"),
    };
    let q = format!(
        "declare function local:each($s) {{
           for $x in $s return (trace($x, 'turn')[. lt 0], {WORK}[. lt 0], $x * xs:integer(doc('d')/d))
         }};
         sum(local:each(1 to 40))"
    );
    let run = |way: Way| {
        let asked = Arc::new(Asked {
            doc: doc.to_sent(),
            by: Mutex::default(),
        });
        let dc = DynamicContext {
            documents: Some(Arc::clone(&asked) as Arc<dyn AvailableDocuments>),
            ..DynamicContext::default()
        };
        let out = outcome_with(&q, way, dc);
        let mut by = asked.by.lock().unwrap().clone();
        assert_eq!(by.len(), 40);
        by.dedup();
        by.sort_by_key(|id| format!("{id:?}"));
        by.dedup();
        (out, by.len())
    };
    let (one, threads) = run((Some(1), None));
    assert_eq!(one.0.as_deref(), Ok("5740"));
    assert_eq!(threads, 1);
    for way in WAYS {
        let (several, threads) = run(way);
        assert_eq!(several, one, "{way:?}");
        assert!(threads > 1, "{way:?}: every turn ran on one thread");
    }
}

/// Gives one document, has it at hand once it has given it, and counts
/// how often it was asked each way.
#[derive(Debug)]
struct AtHand {
    doc: urdr_xdm::SentNode,
    read: std::sync::atomic::AtomicBool,
    asked: std::sync::atomic::AtomicUsize,
    found: std::sync::atomic::AtomicUsize,
}

impl AvailableDocuments for AtHand {
    fn doc(&self, _uri: &str) -> Result<NodeHandle, DynamicError> {
        use std::sync::atomic::Ordering::SeqCst;
        self.asked.fetch_add(1, SeqCst);
        let node = self.doc.to_local();
        self.read.store(true, SeqCst);
        Ok(node)
    }

    fn doc_at_hand(&self, _uri: &str) -> Option<NodeHandle> {
        if !self.read.load(std::sync::atomic::Ordering::SeqCst) {
            return None;
        }
        self.found.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Some(self.doc.to_local())
    }

    fn collection(&self, _uri: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError> {
        Ok(Vec::new())
    }

    fn uri_collection(&self, _uri: Option<&str>) -> Result<Vec<String>, DynamicError> {
        Ok(Vec::new())
    }
}

/// Gives the documents it was made with, each the same node whenever
/// it is asked for, and notes how many threads were inside `doc` at one
/// time: each of the first calls stays a moment to see whether another
/// joins it.
#[derive(Debug)]
struct Readers {
    docs: Vec<urdr_xdm::SentNode>,
    /// What the host says of every document ([`AvailableDocuments::doc_out_of_turn`]).
    out_of_turn: bool,
    calls: std::sync::atomic::AtomicUsize,
    inside: std::sync::atomic::AtomicUsize,
    most: std::sync::atomic::AtomicUsize,
}

impl AvailableDocuments for Readers {
    fn doc(&self, uri: &str) -> Result<NodeHandle, DynamicError> {
        use std::sync::atomic::Ordering::SeqCst;
        let found = uri
            .strip_prefix('d')
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|n| self.docs.get(n));
        let now = self.inside.fetch_add(1, SeqCst) + 1;
        self.most.fetch_max(now, SeqCst);
        let stays = if self.calls.fetch_add(1, SeqCst) < 16 {
            25
        } else {
            0
        };
        let until = std::time::Instant::now() + std::time::Duration::from_millis(stays);
        while self.most.load(SeqCst) < 2 && std::time::Instant::now() < until {
            std::thread::yield_now();
        }
        self.inside.fetch_sub(1, SeqCst);
        found.map(urdr_xdm::SentNode::to_local).ok_or_else(|| {
            DynamicError::w3c(
                "FODC0002",
                format!("no document {uri}"),
                urdr_xq_exec::Span::default(),
            )
        })
    }

    fn doc_out_of_turn(&self, _uri: &str) -> bool {
        self.out_of_turn
    }

    fn collection(&self, _uri: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError> {
        Ok(Vec::new())
    }

    fn uri_collection(&self, _uri: Option<&str>) -> Result<Vec<String>, DynamicError> {
        Ok(Vec::new())
    }
}

/// Where the host reads a document the same whenever it is asked
/// (`doc_out_of_turn`), the turns of a loop that each open a document
/// of their own ask for them at the same time, and the loop gives what
/// one thread gives: the documents, a missing one where one thread
/// finds it missing, and `fn:doc-available`. A host that does not say
/// so is asked by one turn after the other, as before.
#[test]
fn turns_that_each_open_a_document_ask_for_them_at_the_same_time() {
    let docs: Vec<urdr_xdm::SentNode> = evaluate_to_sequence(
        &lower(
            &analyze_query(
                "(0 to 11) ! document { <d>{ . * 3 }</d> }",
                &StaticContext::new(Language::XQuery, Version::V3_1),
                &NoModules,
            )
            .unwrap(),
        )
        .unwrap(),
        &DynamicContext::default(),
    )
    .unwrap()
    .as_slice()
    .iter()
    .map(|item| match item {
        urdr_xdm::Item::Node(n) => n.to_sent(),
        other => panic!("{other:?}"),
    })
    .collect();
    assert_eq!(docs.len(), 12);
    // Every turn opens the document of its number, tests that asking
    // again gives the same node, and asks whether a document that may
    // be missing is there. Turn 31 opens one that is missing.
    let q = format!(
        "declare function local:each($s) {{
           for $x in $s
           let $d := doc(concat('d', if ($x gt 100) then 99 else $x mod 12))
           return (
             {WORK}[. lt 0],
             $x * xs:integer($d/d)
               + (if ($d is doc(concat('d', $x mod 12))) then 0 else 1000000)
               + (if (doc-available(concat('d', $x mod 24))) then 0 else 100000)
           )
         }};
         declare function local:tried($s) {{
           try {{ sum(local:each($s)) }} catch * {{ $err:code }}
         }};
         (local:tried(1 to 60),
          local:tried(for $x in 1 to 60 return if ($x eq 31) then 101 else $x),
          string-join((for $x in reverse(0 to 11) return doc(concat('d', $x)))/d, ' '))"
    );
    let run = |way: Way, out_of_turn: bool| {
        let host = Arc::new(Readers {
            docs: docs.clone(),
            out_of_turn,
            calls: 0.into(),
            inside: 0.into(),
            most: 0.into(),
        });
        let dc = DynamicContext {
            documents: Some(Arc::clone(&host) as Arc<dyn AvailableDocuments>),
            ..DynamicContext::default()
        };
        let out = outcome_with(&q, way, dc);
        (out, host.most.load(std::sync::atomic::Ordering::SeqCst))
    };
    let (one, most) = run((Some(1), None), true);
    let lines: Vec<String> = one.0.clone().unwrap().lines().map(str::to_owned).collect();
    assert_eq!(lines.len(), 3, "{one:?}");
    assert!(lines[1].contains("FODC0002"), "{one:?}");
    assert_eq!(lines[2], "\"0 3 6 9 12 15 18 21 24 27 30 33\"", "{one:?}");
    assert_eq!(most, 1);
    for way in [(Some(2), Some(0)), (Some(4), Some(0))] {
        let (several, most) = run(way, true);
        assert_eq!(several, one, "{way:?}");
        assert!(most > 1, "{way:?}: one turn after the other asked the host");
        // A host that does not say it reads out of turn is asked in turn.
        let (several, most) = run(way, false);
        assert_eq!(several, one, "{way:?}");
        assert_eq!(most, 1, "{way:?}");
    }
}

/// A turn that asks for a document the host has at hand does not wait
/// for the turns before it: it is given the node at once, on its own
/// thread, and the loop gives what one thread gives. On one thread the
/// host is asked the plain way every time.
#[test]
fn a_document_at_hand_is_given_to_a_turn_without_its_waiting() {
    let doc = match evaluate_to_sequence(
        &lower(
            &analyze_query(
                "document { <d>7</d> }",
                &StaticContext::new(Language::XQuery, Version::V3_1),
                &NoModules,
            )
            .unwrap(),
        )
        .unwrap(),
        &DynamicContext::default(),
    )
    .unwrap()
    .as_slice()
    {
        [urdr_xdm::Item::Node(n)] => n.clone(),
        other => panic!("{other:?}"),
    };
    // The address is computed in every turn, and the document is asked
    // for before the turn's work and tested to be the one node.
    let q = format!(
        "declare function local:each($s) {{
           for $x in $s
           let $d := doc(concat('d', substring('x', 2 + $x mod 1)))
           return (
             {WORK}[. lt 0],
             $x * xs:integer($d/d) + (if (doc-available('d') and $d is doc('d')) then 0 else 1000000)
           )
         }};
         sum(local:each(1 to 200))"
    );
    let run = |way: Way| {
        let host = Arc::new(AtHand {
            doc: doc.to_sent(),
            read: false.into(),
            asked: 0.into(),
            found: 0.into(),
        });
        let dc = DynamicContext {
            documents: Some(Arc::clone(&host) as Arc<dyn AvailableDocuments>),
            ..DynamicContext::default()
        };
        let out = outcome_with(&q, way, dc);
        let asked = host.asked.load(std::sync::atomic::Ordering::SeqCst);
        let answers = host.found.load(std::sync::atomic::Ordering::SeqCst);
        (out, asked, answers)
    };
    let (one, asked, answers) = run((Some(1), None));
    assert_eq!(one.0.as_deref(), Ok("140700"));
    // Two calls of `fn:doc` in a turn; `fn:doc-available` asks too.
    assert_eq!((asked, answers), (600, 0));
    for way in [(Some(2), Some(0)), (Some(4), Some(0))] {
        let (several, asked, answers) = run(way);
        assert_eq!(several, one, "{way:?}");
        assert!(
            answers > 0,
            "{way:?}: no turn was given the document at hand"
        );
        assert_eq!(asked + answers, 600, "{way:?}");
    }
}

/// A filter by key over a long sequence is answered from an index
/// (`docs/query/evaluation.md`, filters by key). The threads of a run
/// share the indexes they build, and a thread takes one only for the
/// sequence it was built over: here the turns filter two sequences by
/// turns through one filter, and each count is the one a single thread
/// finds.
#[test]
fn an_index_one_thread_built_answers_the_others_for_the_same_input() {
    let q = format!(
        "declare variable $a := for $i in 1 to 600 return <r k='{{$i mod 7}}'/>;
         declare variable $b := for $i in 1 to 900 return <r k='{{$i mod 11}}'/>;
         declare function local:in($all, $k) {{ count($all[@k = $k]) }};
         declare function local:each($s) {{
           for $x in $s
           return (
             {WORK}[. lt 0],
             local:in($a, string($x mod 7)),
             local:in(if ($x mod 2 eq 0) then $a else $b, string($x mod 5)),
             local:in($b, string($x mod 11))
           )
         }};
         let $counts := local:each(1 to 60)
         return (sum($counts), string-join($counts[position() le 12], ' '))"
    );
    let (result, _) = same_as_ever(&q);
    assert_eq!(
        result.unwrap(),
        "15082\n\"86 82 82 86 86 82 86 82 82 86 86 82\""
    );
}

/// A thread takes the index another built only where the filter reads
/// the sequence that index was built over. Here the first half of the
/// turns filters one sequence, often enough for its index to be built
/// and shared, and the second half filters another through the same
/// filter: the index of the first must not answer for the second.
#[test]
fn an_index_built_over_one_input_does_not_answer_for_another() {
    let q = format!(
        "declare variable $a := for $i in 1 to 600 return <r k='{{$i mod 7}}'/>;
         declare variable $b := for $i in 1 to 900 return <r k='{{$i mod 11}}'/>;
         declare function local:in($all, $k) {{ count($all[@k = $k]) }};
         declare function local:each($s) {{
           for $x in $s
           return (
             {WORK}[. lt 0],
             for $r in 1 to 4
             let $k := string(($x + $r) mod 5)
             return if ($x le 40) then local:in($a, $k) else local:in($b, $k)
           )
         }};
         string-join(local:each(1 to 80) ! string(), ' ')"
    );
    // 600 = 85 * 7 + 5 and 900 = 81 * 11 + 9: the keys 1 to 4 have one
    // more than the key 0 in both.
    let count = |x: usize, r: usize| match (x <= 40, (x + r) % 5) {
        (true, 0) => 85,
        (true, _) => 86,
        (false, 0) => 81,
        (false, _) => 82,
    };
    let expected: Vec<String> = (1..=80)
        .flat_map(|x| (1..=4).map(move |r| (x, r)))
        .map(|(x, r)| count(x, r).to_string())
        .collect();
    let (result, _) = same_as_ever(&q);
    assert_eq!(result.unwrap(), format!("\"{}\"", expected.join(" ")));
}

/// A host that runs many queries gives them one count of the threads
/// they may start together (`DynamicContext::shared_cores`). A query
/// starts no more threads than are free there, gives each back when its
/// loop ends, and has the same outcome with fewer.
#[test]
fn the_hosts_count_over_all_queries_holds_threads_back() {
    let doc = match evaluate_to_sequence(
        &lower(
            &analyze_query(
                "document { <d>7</d> }",
                &StaticContext::new(Language::XQuery, Version::V3_1),
                &NoModules,
            )
            .unwrap(),
        )
        .unwrap(),
        &DynamicContext::default(),
    )
    .unwrap()
    .as_slice()
    {
        [urdr_xdm::Item::Node(n)] => n.clone(),
        other => panic!("{other:?}"),
    };
    let q = format!(
        "declare function local:each($s) {{
           for $x in $s return (trace($x, 'turn')[. lt 0], {WORK}[. lt 0], $x * xs:integer(doc('d')/d))
         }};
         sum(local:each(1 to 40))"
    );
    let run = |free: Option<usize>| {
        let asked = Arc::new(Asked {
            doc: doc.to_sent(),
            by: Mutex::default(),
        });
        let shared = free.map(SharedCores::new);
        let dc = DynamicContext {
            documents: Some(Arc::clone(&asked) as Arc<dyn AvailableDocuments>),
            shared_cores: shared.clone(),
            ..DynamicContext::default()
        };
        let out = outcome_with(&q, (Some(4), Some(0)), dc);
        // Every thread the loop started has ended and is free again.
        assert_eq!(shared.map(|s| s.free()), free);
        let mut by = asked.by.lock().unwrap().clone();
        by.sort_by_key(|id| format!("{id:?}"));
        by.dedup();
        (out, by.len())
    };
    let (alone, threads) = run(None);
    assert_eq!(alone.0.as_deref(), Ok("5740"));
    assert!(threads > 1);
    let (none_free, threads) = run(Some(0));
    assert_eq!(none_free, alone);
    assert_eq!(threads, 1, "a thread was started though none was free");
    let (one_free, threads) = run(Some(1));
    assert_eq!(one_free, alone);
    assert!(threads <= 2, "{threads} threads ran turns with one free");
    let (many_free, _) = run(Some(64));
    assert_eq!(many_free, alone);
}

#[test]
fn a_query_that_is_stopped_stops_on_every_thread() {
    // The turns never end by themselves; the time limit ends them, and
    // the loop with them, soon after it has passed.
    let q = "declare function local:spin($n) { if ($n lt 0) then 0 else local:spin($n + 1) - 1 };
             declare function local:long($x) { sum(for $i in 1 to 100000000 return $i mod $x) };
             declare function local:each($s) { for $x in $s return local:long($x) };
             sum(local:each(1 to 16))";
    for way in [(Some(4), Some(0)), (Some(4), None), (Some(1), None)] {
        let began = std::time::Instant::now();
        let dc = DynamicContext {
            interrupt: Interrupt::with(Some(began + std::time::Duration::from_millis(300)), None),
            ..DynamicContext::default()
        };
        let (result, _) = outcome_with(q, way, dc);
        assert_eq!(result.unwrap_err(), "TIME0001", "{way:?}");
        assert!(
            began.elapsed() < std::time::Duration::from_secs(20),
            "{way:?}: stopped after {:?}",
            began.elapsed()
        );
    }
}

/// A function whose results are kept with their new nodes
/// (`%Q{urn:urdr:internal}memo`).
const MEMO: &str = "declare %Q{urn:urdr:internal}memo function";

/// A `memo` result that holds a new node is computed by the turn one
/// thread would compute it in, whichever turn asked first: the node has
/// the same name on every thread, and every turn gets the same node. A
/// turn that asks before its turn has come computes ahead and then finds
/// that an earlier turn has the result.
#[test]
fn a_memo_result_with_new_nodes_is_the_one_a_single_thread_keeps() {
    let q = format!(
        "{MEMO} local:made($k) {{ <made k='{{$k}}'>{{ {WORK} }}</made> }};
         declare function local:each($s) {{
           for $x in $s
           let $m := local:made($x mod 3)
           return <t n='{{$x}}' id='{{generate-id($m)}}' own='{{generate-id(<own/>)}}'
                     same='{{$m is local:made($x mod 3)}}'/>
         }};
         let $all := local:each(1 to 40)
         return <all ids='{{count(distinct-values($all/@id))}}'>{{$all}}</all>"
    );
    let (result, _) = same_on_every_thread(&q);
    let result = result.unwrap();
    assert!(result.contains("ids=\"3\""), "{result}");
    assert!(!result.contains("same=\"false\""), "{result}");
}

/// A `memo` result without a new node is computed by whichever turn
/// asks first, and by two at once. Whether a turn found it or computed
/// it leaves no mark: the trees the turn makes afterwards have the same
/// names, though computing the result divides a loop of its own, which
/// takes a count of the turn.
#[test]
fn a_memo_result_without_new_nodes_leaves_no_mark_on_its_turn() {
    let q = format!(
        "{MEMO} local:table($k) {{
           let $s := 1 to 20 return sum(for $i in $s return $i * $k) + {WORK}
         }};
         declare %Q{{urn:urdr:internal}}memo-unobserved function local:quiet($k) {{
           let $s := 1 to 5 return count(for $i in $s return $i + $k)
         }};
         declare function local:each($s) {{
           for $x in $s
           return <t n='{{$x}}' v='{{local:table($x mod 4)}}' q='{{local:quiet($x mod 2)}}'
                     after='{{generate-id(<own/>)}}'/>
         }};
         <all>{{ local:each(1 to 40) }}</all>"
    );
    let (result, _) = same_on_every_thread(&q);
    assert!(result.unwrap().contains("<t n=\"40\""));
}

/// What computing a `memo` result writes is written once, by the turn
/// one thread would compute it in: a turn that computed ahead and then
/// found the result of an earlier turn has written nothing.
#[test]
fn a_memo_result_that_writes_is_written_once_in_its_turn() {
    let q = format!(
        "{MEMO} local:said($k) {{ trace($k, 'made')[. lt 0], {WORK} + $k }};
         declare function local:each($s) {{
           for $x in $s return (trace($x, 'turn')[. lt 0], local:said($x mod 3) + $x)
         }};
         sum(local:each(1 to 30))"
    );
    let (result, traces) = same_as_ever(&q);
    result.unwrap();
    assert_eq!(traces.len(), 33, "{traces:?}");
    assert_eq!(
        traces[..6],
        [
            "turn: 1", "made: 1", "turn: 2", "made: 2", "turn: 3", "made: 0"
        ],
        "{traces:?}"
    );
}

/// A `memo` computation that comes to a step only the front may take
/// (here the first reading of a global variable) is given up when a turn
/// made it ahead of its turn, and made again at the front: what it had
/// written by then is not written twice.
#[test]
fn a_memo_computation_that_needs_the_front_is_made_there() {
    let q = format!(
        "declare variable $late := <late>{{ {WORK} }}</late>;
         {MEMO} local:needs($k) {{
           trace($k, 'before')[. lt 0], <n k='{{$k}}' late='{{generate-id($late)}}'/>
         }};
         declare function local:each($s) {{
           for $x in $s return <t n='{{$x}}' id='{{generate-id(local:needs($x mod 3))}}'/>
         }};
         <all>{{ local:each(1 to 30) }}</all>"
    );
    let (result, traces) = same_on_every_thread(&q);
    result.unwrap();
    assert_eq!(traces, ["before: 1", "before: 2", "before: 0"]);
}

/// A table every turn of a loop needs is one call of a `memo` function
/// that the threads come to together: one of them computes it, and the
/// others wait for that result. The same holds for a result that is
/// computed from the result of another call, which one thread may be at
/// when another needs it.
#[test]
fn a_table_every_turn_needs_is_the_same_on_every_thread() {
    let q = format!(
        "{MEMO} local:table($n) {{
           map:merge(for $i in 1 to $n return map:entry($i, $i * $i mod 97))
         }};
         {MEMO} local:upto($k) {{
           if ($k le 1) then 1
           else (local:upto($k - 1) + local:table(3000)($k)) mod 1000003
         }};
         declare function local:each($s) {{
           for $x in $s
           return local:table(3000)($x) + local:upto($x mod 40 + 1) + {WORK}
         }};
         (sum(local:each(1 to 400)), count(distinct-values(local:each(1 to 60))))"
    );
    let (result, traces) = same_as_ever(&q);
    let result = result.unwrap();
    assert_eq!(result.lines().count(), 2, "{result}");
    assert!(traces.is_empty());
}

/// A large map another thread made is read where it is kept, not
/// copied: a turn finds in it what one thread finds, in the same order,
/// and a map it makes of it by adding or removing an entry is its own,
/// which leaves the table as it was for every other turn.
#[test]
fn a_table_from_another_thread_is_read_and_changed_as_on_one_thread() {
    let q = format!(
        "{MEMO} local:table($n) {{
           map:merge(for $i in 1 to $n return map:entry($i, ($i, 'v' || $i)))
         }};
         declare function local:each($s) {{
           for $x in $s
           let $t := local:table(500)
           let $put := map:put(map:put($t, $x, 'new'), 'k' || $x, $x)
           let $less := map:remove($t, $x + 1)
           return string-join((
             $t($x)[2], $t($x + 0.0)[1] + {WORK}, $put($x), $put('k' || $x),
             map:size($t), map:size($put), map:size($less),
             map:keys($less)[position() = (1, $x, last())],
             map:keys($put)[last()],
             exists($less($x + 1)), map:contains($t, 501),
             sum(map:for-each($t, function($k, $v) {{ $v[1] }})),
             deep-equal($t, map:put($less, $x + 1, ($x + 1, 'v' || ($x + 1))))
           ) ! string(.), ' ')
         }};
         let $all := local:each(1 to 200)
         return (count($all), $all[position() = (1, 2, 200)])"
    );
    let (result, _) = same_as_ever(&q);
    let result = result.unwrap();
    let lines: Vec<&str> = result.lines().collect();
    assert_eq!(lines[0], "200", "{result}");
    // The second value, the entry put, the sizes of the three maps, the
    // keys of the map with one removed, the last key put, and the rest.
    assert_eq!(
        lines[1], "\"v1 904 new 1 500 501 499 1 500 k1 false false 125250 true\"",
        "{result}"
    );
}

/// A thread that runs turns apart is sent the variables of the call
/// that its turns read, however they read them: in the turn itself, in
/// a loop or a predicate inside it, through a function item made before
/// the loop. A variable no turn reads is not sent, and a turn finds
/// every other as one thread does.
#[test]
fn a_turn_reads_the_variables_of_its_call_on_every_thread() {
    let q = format!(
        "declare function local:each($s, $a, $unread, $b) {{
           let $long := (1 to 20000) ! string(.)
           let $c := $a * 2
           let $f := function($v) {{ $v + $b }}
           let $d := <d n='{{$b}}'/>
           for $x at $p in $s
           let $inner := $c + $x
           return (
             $inner + $a + $f($p) + {WORK},
             (for $y in 1 to 3 return $y * $c)[. gt $b],
             string($d/@n),
             count($s[. le $x])
           )
         }};
         let $all := local:each(1 to 300, 7, (1 to 1000) ! <u/>, 5)
         return (
           count($all),
           sum($all[. instance of xs:integer]),
           $all[position() = (1, 2, 3, 4, 5, 6, last())]
         )"
    );
    let (result, _) = same_as_ever(&q);
    let result = result.unwrap();
    let lines: Vec<&str> = result.lines().collect();
    // Six items a turn: a sum, 14, 28 and 42, the attribute, a count.
    assert_eq!(lines[0], "1800", "{result}");
    assert_eq!(&lines[3..7], ["14", "28", "42", "\"5\""], "{result}");
    assert_eq!(lines[8], "300", "{result}");
}

/// A `memo` computation that fails ahead of its turn fails where one
/// thread would have it fail, and a turn that catches the error goes on.
#[test]
fn a_memo_computation_that_fails_fails_in_its_turn() {
    let q = format!(
        "{MEMO} local:fails($k) {{
           if ($k eq 1) then xs:integer('no') else <ok k='{{$k}}'>{{ {WORK} }}</ok>
         }};
         declare function local:each($s) {{
           for $x in $s
           return try {{ generate-id(local:fails($x mod 3)) }} catch * {{ 'caught' }}
         }};
         declare function local:plain($s) {{
           for $x in $s return generate-id(local:fails($x mod 3))
         }};
         (string-join(local:each(1 to 30), ' '), local:plain(2 to 30))"
    );
    let (result, _) = same_on_every_thread(&q);
    assert_eq!(result.unwrap_err(), "FORG0001");
}

/// Every kind of value goes from one thread to another and is the same
/// value there (decision `values-per-thread`): the items of the loop,
/// the variables of the call around it, what a turn gives, and the
/// value of an error a turn raises. Function items are called on the
/// thread they came to, with the variables they closed over.
#[test]
fn values_of_every_kind_cross_between_the_threads() {
    let q = format!(
        "declare function local:each($fs, $xs, $m) {{
           for $f at $p in $fs
           let $r := $f($p) + count(({WORK})[. lt 0])
           return (
             $r,
             map {{ 'p': $p, 'xs': $xs[position() le 3] }},
             [ $p, $m?b?2, $xs[last()] ],
             function($k) {{ $k + $r + count($xs) }},
             $m?a[$p]
           )
         }};
         let $xs := (1 to 300)
         let $m := map {{ 'a': $xs, 'b': [ $xs, 'x' ] }}
         let $add := function($i) {{ $i + count($xs) }}
         let $fs := (function($i) {{ $add($i) + $m?a[2] }}, $add(?), sum#1, for $n in (2, 3) return function($i) {{ $i * $n }})
         return local:each(($fs, $fs), $xs, $m) ! (
           typeswitch (.)
             case map(*) return (?p, ?xs)
             case array(*) return ?*
             case function(*) return .(1)
             default return .
         )"
    );
    let (result, _) = same_as_ever(&q);
    let result = result.unwrap();
    assert!(
        result.starts_with("303\n1\n1\n2\n3\n1\n\"x\"\n300\n604\n1\n"),
        "{result}"
    );
    // The value of an error that leaves the loop, raised in a turn that
    // another thread may run.
    let q = format!(
        "declare function local:each($s) {{
           for $x in $s
           return if ($x eq 37)
             then error(xs:QName('local:stop'), 'stop',
                        ($x, map {{ 'f': function($k) {{ $k * $x }}, 'all': $s }}))
             else {WORK} + $x
         }};
         try {{ sum(local:each(1 to 60)) }}
         catch local:stop {{ $err:value[1], $err:value[2]?f(2), count($err:value[2]?all) }}"
    );
    let (result, _) = same_as_ever(&q);
    assert_eq!(result.unwrap(), "37\n74\n60");
}

/// The threads that help with a run go from loop to loop (decision
/// `values-per-thread`, step 4): however many of its loops are divided,
/// one after another, the run has no more threads than it may have.
/// Before, every divided loop started threads of its own.
#[test]
fn the_helpers_of_a_run_go_from_loop_to_loop() {
    let doc = match evaluate_to_sequence(
        &lower(
            &analyze_query(
                "document { <d>7</d> }",
                &StaticContext::new(Language::XQuery, Version::V3_1),
                &NoModules,
            )
            .unwrap(),
        )
        .unwrap(),
        &DynamicContext::default(),
    )
    .unwrap()
    .as_slice()
    {
        [urdr_xdm::Item::Node(n)] => n.clone(),
        other => panic!("{other:?}"),
    };
    // Thirty loops, each with eight turns that all ask the host.
    let q = format!(
        "declare variable $g := (1 to 300) ! string(.);
         declare function local:each($s, $k) {{
           for $x in $s
           return ({WORK}[. lt 0], $x * $k * xs:integer(doc('d')/d) + count($g[. = string($x)]))
         }};
         sum(for $k in 1 to 30 return sum(local:each(1 to 8, $k)))"
    );
    let run = |way: Way| {
        let asked = Arc::new(Asked {
            doc: doc.to_sent(),
            by: Mutex::default(),
        });
        let dc = DynamicContext {
            documents: Some(Arc::clone(&asked) as Arc<dyn AvailableDocuments>),
            ..DynamicContext::default()
        };
        let out = outcome_with(&q, way, dc);
        let mut by = asked.by.lock().unwrap().clone();
        assert_eq!(by.len(), 30 * 8);
        by.sort_by_key(|id| format!("{id:?}"));
        by.dedup();
        (out, by.len())
    };
    let (one, threads) = run((Some(1), None));
    assert_eq!(one.0.as_deref(), Ok("117420"));
    assert_eq!(threads, 1);
    for way in WAYS {
        let (several, threads) = run(way);
        assert_eq!(several, one, "{way:?}");
        let cores = way.0.unwrap();
        assert!(threads > 1, "{way:?}: every turn ran on one thread");
        assert!(
            threads <= cores,
            "{way:?}: {threads} threads ran the turns of a run that may have {cores}"
        );
    }
}

/// A helper goes on to the next loop with what it has read and built,
/// and without what the last loop left it in the middle of: a turn that
/// was no longer wanted, a turn that failed, a variable or a `memo`
/// result it was computing. So loop after loop gives what one thread
/// gives, whatever the loops before did.
#[test]
fn a_helper_goes_on_as_one_thread_would_whatever_the_last_loop_did() {
    let q = format!(
        "declare variable $rows := for $i in 1 to 400 return <r k='{{$i mod 9}}' n='{{$i}}'/>;
         declare variable $late := sum(for $i in 1 to 200 return $i);
         {MEMO} local:of($k) {{ <of k='{{$k}}'>{{ count($rows[@k = string($k)]) }}</of> }};
         declare function local:first($s, $from) {{
           head(for $x in $s return ({WORK}[. lt 0], $x[. ge $from]))
         }};
         declare function local:fails($s, $at) {{
           try {{
             sum(for $x in $s
                 return ({WORK}[. lt 0], if ($x eq $at) then error(xs:QName('local:e'), 'no', $x) else $x))
           }} catch * {{ -$err:value }}
         }};
         declare function local:counts($s, $k) {{
           for $x in $s
           return ({WORK}[. lt 0], count($rows[@k = string(($x + $k) mod 9)]) + xs:integer(local:of($x mod 4)))
         }};
         declare function local:nested($s, $k) {{
           for $x in $s return sum(local:counts($s[. le $x], $k)) + $late
         }};
         for $k in 1 to 6
         return (
           local:first(1 to 30, $k * 3),
           local:fails(1 to 20, $k + 4),
           sum(local:counts(1 to 12, $k)),
           string-join(local:nested(1 to 4, $k) ! string(.), ' '),
           generate-id(local:of($k mod 4)) eq generate-id(local:of($k mod 4))
         )"
    );
    let (result, _) = same_as_ever(&q);
    let result = result.unwrap();
    let lines: Vec<&str> = result.lines().collect();
    assert_eq!(lines.len(), 30, "{result}");
    assert_eq!(&lines[..3], ["3", "-5", "1072"], "{result}");
    assert_eq!(lines[3], "\"20190 20280 20370 20458\"", "{result}");
    assert_eq!(lines[4], "true()", "{result}");
    assert_eq!(&lines[25..28], ["18", "-10", "1069"], "{result}");
}

/// A loop of very many short turns is taken in runs of turns, not turn
/// by turn (how many turns a run has follows from the work of a turn and
/// from `cores_from`). What the runs give together is what one thread
/// gives: the items in order, the trace lines, the names of the nodes,
/// the error of a turn in the middle of a run with what the turns before
/// it gave, the item a taker stops at, and a global variable that is
/// first read deep inside a run.
#[test]
fn a_loop_of_many_short_turns_is_taken_in_runs() {
    let q = "declare variable $late := count(for $i in 1 to 40 return <n/>) + 2;
         declare function local:all($s) {
           for $x at $p in $s
           return <t p='{$p}'>{ $x * 2 + (if ($x mod 700 eq 0) then $late else 0) }</t>
         };
         declare function local:some($s) {
           for $x in $s
           return (if ($x mod 997 eq 0) then trace($x, 'at') else (), $x mod 13)
         };
         declare function local:fails($s, $at) {
           for $x in $s
           return if ($x eq $at) then error(xs:QName('local:e'), 'no', $x) else <ok>{ $x }</ok>
         };
         declare function local:tried($s, $at) {
           try { count(local:fails($s, $at)) } catch * { -$err:value }
         };
         declare function local:first($s, $n) {
           subsequence(for $x in $s return <f>{ $x }</f>, 1, $n)
         };
         let $all := local:all(1 to 6000)
         return (
           count($all),
           string-join($all[position() = (1, 700, 1400, 5999, 6000)] ! string(.), ' '),
           string-join($all[position() = (1, 2, 3001, 6000)] ! generate-id(.), ' '),
           sum(local:some(1 to 5000)),
           local:tried(1 to 4000, 2345),
           local:tried(1 to 4000, 1),
           local:tried(1 to 4000, 4000),
           count(local:first(1 to 9000, 1234)),
           string(local:first(1 to 9000, 1234)[last()])
         )";
    let one = outcome(q, (Some(1), None));
    let (result, traces) = &one;
    let result = result.as_ref().unwrap();
    let lines: Vec<&str> = result.lines().collect();
    assert_eq!(lines[0], "6000", "{result}");
    assert_eq!(lines[1], "\"2 1442 2842 11998 12000\"", "{result}");
    assert_eq!(
        &lines[3..],
        ["44943", "-2345", "-1", "-4000", "1234", "\"1234\""]
    );
    assert_eq!(
        traces,
        &["at: 997", "at: 1994", "at: 2991", "at: 3988", "at: 4985"]
    );
    for round in 0..2 {
        for way in [
            (Some(2), Some(64)),
            (Some(4), Some(64)),
            (Some(3), Some(512)),
            (Some(4), Some(16)),
            (Some(2), Some(4096)),
            (Some(2), None),
            (Some(4), None),
        ] {
            assert_eq!(outcome(q, way), one, "{way:?}, round {round}");
        }
    }
}

/// A loop whose every turn takes a step that needs the front gains
/// nothing from its threads, which only wait for each other: after a
/// few milliseconds it goes on alone, and when the function is called
/// again its loop is not divided. It gives what one thread gives: the
/// items in order, the names of the nodes, the trace lines, the error
/// of a late turn, and one item out of the middle.
#[test]
fn a_loop_whose_turns_wait_for_each_other_goes_on_alone() {
    let q = "declare function local:each($s, $fails) {
           for $x in $s
           let $r := random-number-generator($x)?permute(1 to 3)
           return (
             if ($x mod 5000 eq 0) then trace($x, 'at') else (),
             if ($x eq $fails) then error(xs:QName('local:e'), 'no', $x) else <r n='{$x}'>{ $r }</r>
           )
         };
         declare function local:tried($s, $fails) {
           try { count(local:each($s, $fails)) } catch * { -$err:value }
         };
         let $all := local:each(1 to 20000, 0)
         return (
           count($all),
           string-join($all[position() = (1, 2, 9999, 20000)] ! generate-id(.), ' '),
           string-join($all[position() = (1, 10000, 20000)] ! string(.), '|'),
           local:tried(1 to 12000, 11999),
           local:tried(1 to 12000, 0),
           string(subsequence(local:each(1 to 12000, 0), 7000, 1)/@n)
         )";
    let one = outcome(q, (Some(1), None));
    let (result, traces) = &one;
    let result = result.as_ref().unwrap();
    let lines: Vec<&str> = result.lines().collect();
    // `fn:trace` gives its value: four more items, or two.
    assert_eq!(lines[0], "20004", "{result}");
    assert_eq!(&lines[3..], ["-11999", "12002", "\"6999\""], "{result}");
    assert_eq!(traces.len(), 4 + 2 + 2 + 2, "{traces:?}");
    for way in [(Some(2), None), (Some(4), None), (Some(4), Some(64))] {
        assert_eq!(outcome(q, way), one, "{way:?}");
    }
}
