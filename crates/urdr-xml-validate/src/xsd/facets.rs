//! Reading the facets of a simple type's restriction (XSD 1.1 Part 2,
//! section 4.3) and checking that they restrict the base type: each facet
//! applies to the type, has a value of the right kind, and narrows what
//! the base type allows.

use std::cmp::Ordering;

use urdr_xdm::{AtomicType, AtomicValue, NodeHandle, XS_NAMESPACE};
use urdr_xsd_regex::Regex;
use urdr_xsd_types::restriction::{ExplicitTimezone, Facets, Patterns, WhiteSpace, digits, order};

use super::components::{Schema, SimpleType, TypeKind, TypeRef, Variety};
use super::error::{SchemaError, SchemaErrorKind};
use super::simple::{self, Scope};

type R<T> = Result<T, SchemaError>;

fn invalid(constraint: &'static str, message: impl Into<String>) -> SchemaError {
    SchemaError::new(SchemaErrorKind::Invalid(constraint), message)
}

fn unsupported(what: impl Into<String>) -> SchemaError {
    SchemaError::new(SchemaErrorKind::Unsupported, what)
}

fn attr(node: &NodeHandle, local: &str) -> Option<String> {
    node.attributes()
        .find(|a| {
            a.name()
                .is_some_and(|n| n.namespace().is_none() && n.local_name() == local)
        })
        .map(|a| a.string_value())
}

/// The variety, facets and fixed facets a type passes on to a restriction
/// of it.
fn inherited(schema: &Schema, base: TypeRef) -> (Variety, Facets, Vec<&'static str>) {
    match base {
        TypeRef::Defined(id) => {
            if let TypeKind::Simple(st) = &schema.type_def(id).kind {
                return (st.variety.clone(), (*st.facets).clone(), st.fixed.clone());
            }
            (
                Variety::Atomic(AtomicType::String),
                Facets::default(),
                Vec::new(),
            )
        }
        TypeRef::Builtin(a) => {
            let mut facets = Facets::default();
            let mut fixed = Vec::new();
            if WhiteSpace::of(a) == WhiteSpace::Collapse && a.primitive() != AtomicType::String {
                fixed.push("whiteSpace");
            }
            if a.is_subtype_of(AtomicType::Integer) {
                facets.fraction_digits = Some(0);
                fixed.push("fractionDigits");
            }
            // The integer types' ranges are bounds that derived types
            // must stay within.
            let (min, max) = urdr_xsd_types::facets::integer_range(a);
            let int = |i: i128| {
                i64::try_from(i)
                    .map(AtomicValue::integer)
                    .unwrap_or_else(|_| AtomicValue::integer(u64::MAX))
            };
            facets.min_inclusive = min.map(int);
            facets.max_inclusive = max.map(int);
            if a == AtomicType::DateTimeStamp {
                facets.explicit_timezone = Some(ExplicitTimezone::Required);
            }
            (Variety::Atomic(a), facets, fixed)
        }
        TypeRef::AnyType | TypeRef::AnySimpleType => (
            Variety::Atomic(AtomicType::AnyAtomicType),
            Facets::default(),
            Vec::new(),
        ),
    }
}

/// Whether a facet applies to a type of this variety (XSD 1.1 Part 2,
/// section 4.1.5 and the fundamental facets of each primitive type).
fn applies(facet: &str, variety: &Variety) -> bool {
    const LENGTHS: &[&str] = &["length", "minLength", "maxLength"];
    const BOUNDS: &[&str] = &[
        "minInclusive",
        "minExclusive",
        "maxInclusive",
        "maxExclusive",
    ];
    if matches!(facet, "pattern" | "enumeration") {
        return true;
    }
    match variety {
        Variety::Union(_) => false,
        Variety::List(_) => LENGTHS.contains(&facet) || facet == "whiteSpace",
        Variety::Atomic(a) => {
            if facet == "whiteSpace" {
                return true;
            }
            let p = a.primitive();
            match p {
                AtomicType::String
                | AtomicType::AnyUri
                | AtomicType::HexBinary
                | AtomicType::Base64Binary
                | AtomicType::QName
                | AtomicType::Notation => LENGTHS.contains(&facet),
                AtomicType::Boolean => false,
                AtomicType::Decimal => {
                    BOUNDS.contains(&facet) || matches!(facet, "totalDigits" | "fractionDigits")
                }
                AtomicType::Float | AtomicType::Double | AtomicType::Duration => {
                    BOUNDS.contains(&facet)
                }
                AtomicType::DateTime
                | AtomicType::Date
                | AtomicType::Time
                | AtomicType::GYearMonth
                | AtomicType::GYear
                | AtomicType::GMonthDay
                | AtomicType::GDay
                | AtomicType::GMonth => BOUNDS.contains(&facet) || facet == "explicitTimezone",
                _ => false,
            }
        }
    }
}

fn number(facet: &str, value: &str, positive: bool) -> R<u64> {
    let v = urdr_xsd_types::collapse(value);
    let digits = v.strip_prefix('+').unwrap_or(&v);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid(
            "s4s-att-invalid-value",
            format!("'{value}' is not a valid value for xs:{facet}"),
        ));
    }
    let n = digits.parse::<u64>().unwrap_or(u64::MAX);
    if positive && n == 0 {
        return Err(invalid(
            "s4s-att-invalid-value",
            format!("xs:{facet} must be positive"),
        ));
    }
    Ok(n)
}

/// The derived types' rules for a bound: what its value must be against
/// each of the base type's bounds (XSD 1.1 Part 2, the
/// `*-valid-restriction` constraints).
fn bound_allowed(facet: &str, base: &str, o: Ordering) -> bool {
    use Ordering::{Equal, Greater, Less};
    match (facet, base) {
        // The same kind of bound: no wider than the base's.
        ("minInclusive" | "minExclusive", "minInclusive")
        | ("minExclusive", "minExclusive")
        | ("maxInclusive", "minInclusive") => o != Less,
        ("maxInclusive" | "maxExclusive", "maxInclusive")
        | ("maxExclusive", "maxExclusive")
        | ("minInclusive", "maxInclusive") => o != Greater,
        ("minInclusive" | "maxInclusive", "minExclusive") | ("maxExclusive", "minInclusive") => {
            o == Greater
        }
        ("maxExclusive", "minExclusive") => o == Greater,
        ("minInclusive" | "maxInclusive" | "minExclusive", "maxExclusive") => o == Less,
        ("minExclusive", "maxInclusive") => o != Greater,
        _ => o == Equal,
    }
}

fn bound<'a>(facets: &'a Facets, name: &str) -> Option<&'a AtomicValue> {
    match name {
        "minInclusive" => facets.min_inclusive.as_ref(),
        "minExclusive" => facets.min_exclusive.as_ref(),
        "maxInclusive" => facets.max_inclusive.as_ref(),
        "maxExclusive" => facets.max_exclusive.as_ref(),
        _ => None,
    }
}

const BOUND_NAMES: [&str; 4] = [
    "minInclusive",
    "minExclusive",
    "maxInclusive",
    "maxExclusive",
];

/// Builds the restriction of `base` by the facet elements `nodes`.
pub(super) fn restrict(
    schema: &Schema,
    base: TypeRef,
    nodes: &[NodeHandle],
    final_derivations: Vec<&'static str>,
) -> R<SimpleType> {
    let (variety, base_facets, base_fixed) = inherited(schema, base);
    if let Variety::Atomic(AtomicType::Notation) = variety {
        return Err(unsupported(
            "restrictions of xs:NOTATION are not supported yet",
        ));
    }
    let mut facets = base_facets.clone();
    let mut fixed = base_fixed.clone();
    let mut seen: Vec<String> = Vec::new();
    let mut patterns = Patterns {
        sources: Vec::new(),
        compiled: Vec::new(),
    };
    let mut enumeration: Option<Vec<Vec<AtomicValue>>> = None;
    for node in nodes {
        let in_xs = node
            .name()
            .is_some_and(|n| n.namespace() == Some(XS_NAMESPACE));
        let name = node
            .name()
            .map(|n| n.local_name().to_owned())
            .unwrap_or_default();
        if !in_xs {
            return Err(unsupported(format!("the facet {name} is not supported")));
        }
        let facet: &'static str = match name.as_str() {
            "length" => "length",
            "minLength" => "minLength",
            "maxLength" => "maxLength",
            "pattern" => "pattern",
            "enumeration" => "enumeration",
            "whiteSpace" => "whiteSpace",
            "maxInclusive" => "maxInclusive",
            "maxExclusive" => "maxExclusive",
            "minInclusive" => "minInclusive",
            "minExclusive" => "minExclusive",
            "totalDigits" => "totalDigits",
            "fractionDigits" => "fractionDigits",
            "explicitTimezone" => "explicitTimezone",
            // The reader compiles assertions; they need its static context.
            "assertion" => continue,
            other => {
                return Err(invalid(
                    "s4s-elt-invalid-content",
                    format!("xs:{other} is not a facet"),
                ));
            }
        };
        let Some(value) = attr(node, "value") else {
            return Err(invalid(
                "s4s-att-must-appear",
                format!("xs:{facet} needs @value"),
            ));
        };
        if !applies(facet, &variety) {
            return Err(invalid(
                "cos-applicable-facets",
                format!("xs:{facet} does not apply to this type"),
            ));
        }
        if !matches!(facet, "pattern" | "enumeration") {
            if seen.iter().any(|s| s == facet) {
                return Err(invalid(
                    "src-single-facet-value",
                    format!("xs:{facet} appears twice in one restriction"),
                ));
            }
            seen.push(facet.to_owned());
        }
        let is_fixed = attr(node, "fixed")
            .is_some_and(|v| matches!(urdr_xsd_types::collapse(&v).as_ref(), "true" | "1"));
        let scope = Scope::of(node);
        match facet {
            "pattern" => {
                let regex = Regex::xsd(&value).map_err(|e| {
                    invalid(
                        "cos-pattern-valid",
                        format!("'{value}' is not a valid pattern: {}", e.message()),
                    )
                })?;
                patterns.sources.push(value);
                patterns.compiled.push(regex);
            }
            "enumeration" => {
                let v = simple::value(schema, base, &value, &scope).map_err(|(_, m)| {
                    invalid(
                        "enumeration-valid-restriction",
                        format!(
                            "the enumeration value '{value}' is not valid for the base type: {m}"
                        ),
                    )
                })?;
                enumeration.get_or_insert_with(Vec::new).push(v);
            }
            "whiteSpace" => {
                let ws = match urdr_xsd_types::collapse(&value).as_ref() {
                    "preserve" => WhiteSpace::Preserve,
                    "replace" => WhiteSpace::Replace,
                    "collapse" => WhiteSpace::Collapse,
                    _ => {
                        return Err(invalid(
                            "s4s-att-invalid-value",
                            format!("'{value}' is not a valid xs:whiteSpace"),
                        ));
                    }
                };
                let current = base_facets.white_space.unwrap_or(match &variety {
                    Variety::Atomic(a) => WhiteSpace::of(*a),
                    _ => WhiteSpace::Collapse,
                });
                if ws < current || (base_fixed.contains(&"whiteSpace") && ws != current) {
                    return Err(invalid(
                        "whiteSpace-valid-restriction",
                        "xs:whiteSpace may not be looser than the base type's",
                    ));
                }
                facets.white_space = Some(ws);
            }
            "length" | "minLength" | "maxLength" | "totalDigits" | "fractionDigits" => {
                let n = number(facet, &value, facet == "totalDigits")?;
                let old = match facet {
                    "length" => base_facets.length,
                    "minLength" => base_facets.min_length,
                    "maxLength" => base_facets.max_length,
                    "totalDigits" => base_facets.total_digits.map(u64::from),
                    _ => base_facets.fraction_digits.map(u64::from),
                };
                let narrower = match (facet, old) {
                    (_, None) => true,
                    ("length", Some(o)) => n == o,
                    ("minLength", Some(o)) => n >= o,
                    (_, Some(o)) => n <= o,
                };
                if !narrower || (base_fixed.contains(&facet) && old.is_some_and(|o| o != n)) {
                    return Err(invalid(
                        valid_restriction(facet),
                        format!("xs:{facet} {n} does not narrow the base type's"),
                    ));
                }
                set_number(&mut facets, facet, n);
            }
            "explicitTimezone" => {
                let tz = match urdr_xsd_types::collapse(&value).as_ref() {
                    "required" => ExplicitTimezone::Required,
                    "prohibited" => ExplicitTimezone::Prohibited,
                    "optional" => ExplicitTimezone::Optional,
                    _ => {
                        return Err(invalid(
                            "s4s-att-invalid-value",
                            format!("'{value}' is not a valid xs:explicitTimezone"),
                        ));
                    }
                };
                let old = base_facets.explicit_timezone;
                if old.is_some_and(|o| o != ExplicitTimezone::Optional && o != tz)
                    || (base_fixed.contains(&"explicitTimezone") && old.is_some_and(|o| o != tz))
                {
                    return Err(invalid(
                        "explicitTimezone-valid-restriction",
                        "xs:explicitTimezone may not loosen the base type's",
                    ));
                }
                facets.explicit_timezone = Some(tz);
            }
            _ => {
                // A bound: a value of the base type's built-in type that
                // lies within the base type's bounds.
                let Variety::Atomic(a) = variety else {
                    return Err(invalid(
                        "cos-applicable-facets",
                        "a bound needs an atomic type",
                    ));
                };
                let v = urdr_xsd_types::parse(a, &value, &scope).map_err(|e| {
                    invalid(
                        valid_restriction(facet),
                        format!("'{value}' is not a valid xs:{facet}: {e}"),
                    )
                })?;
                if let Some((total, fraction)) = digits(&v)
                    && (base_facets.total_digits.is_some_and(|t| total > t)
                        || base_facets.fraction_digits.is_some_and(|f| fraction > f))
                {
                    return Err(invalid(
                        valid_restriction(facet),
                        format!("xs:{facet} '{value}' has more digits than the base type allows"),
                    ));
                }
                for b in BOUND_NAMES {
                    if let Some(old) = bound(&base_facets, b) {
                        let ok = order(&v, old).is_some_and(|o| bound_allowed(facet, b, o));
                        if !ok
                            || (b == facet
                                && base_fixed.contains(&facet)
                                && order(&v, old) != Some(Ordering::Equal))
                        {
                            return Err(invalid(
                                valid_restriction(facet),
                                format!("xs:{facet} '{value}' is outside the base type's xs:{b}"),
                            ));
                        }
                    }
                }
                match facet {
                    "minInclusive" => {
                        facets.min_inclusive = Some(v);
                        facets.min_exclusive = None;
                    }
                    "minExclusive" => {
                        facets.min_exclusive = Some(v);
                        facets.min_inclusive = None;
                    }
                    "maxInclusive" => {
                        facets.max_inclusive = Some(v);
                        facets.max_exclusive = None;
                    }
                    _ => {
                        facets.max_exclusive = Some(v);
                        facets.max_inclusive = None;
                    }
                }
            }
        }
        if is_fixed && !fixed.contains(&facet) {
            fixed.push(facet);
        }
    }
    let both = |a: &str, b: &str| seen.iter().any(|s| s == a) && seen.iter().any(|s| s == b);
    // XSD 1.1 allows length beside minLength or maxLength only when the
    // latter repeats the base type's own, which had no length.
    let repeats = |own: Option<u64>, old: Option<u64>| own == old && base_facets.length.is_none();
    if (both("length", "minLength") && !repeats(facets.min_length, base_facets.min_length))
        || (both("length", "maxLength") && !repeats(facets.max_length, base_facets.max_length))
    {
        return Err(invalid(
            "length-minLength-maxLength",
            "a restriction has both xs:length and xs:minLength or xs:maxLength",
        ));
    }
    if both("minInclusive", "minExclusive") || both("maxInclusive", "maxExclusive") {
        return Err(invalid(
            "minInclusive-minExclusive",
            "a restriction has both an inclusive and an exclusive bound on one side",
        ));
    }
    if !patterns.compiled.is_empty() {
        facets.patterns.push(patterns);
    }
    if let Some(e) = enumeration {
        facets.enumeration = Some(e);
    }
    consistent(&facets)?;
    let assertions = match base {
        TypeRef::Defined(id) => match &schema.type_def(id).kind {
            TypeKind::Simple(st) => st.assertions.clone(),
            TypeKind::Complex(_) => Vec::new(),
        },
        _ => Vec::new(),
    };
    Ok(SimpleType {
        variety,
        facets: Box::new(facets),
        fixed,
        final_derivations,
        value_type: None,
        assertions,
    })
}

fn valid_restriction(facet: &str) -> &'static str {
    match facet {
        "length" => "length-valid-restriction",
        "minLength" => "minLength-valid-restriction",
        "maxLength" => "maxLength-valid-restriction",
        "totalDigits" => "totalDigits-valid-restriction",
        "fractionDigits" => "fractionDigits-valid-restriction",
        "minInclusive" => "minInclusive-valid-restriction",
        "minExclusive" => "minExclusive-valid-restriction",
        "maxInclusive" => "maxInclusive-valid-restriction",
        _ => "maxExclusive-valid-restriction",
    }
}

fn set_number(facets: &mut Facets, facet: &str, n: u64) {
    let small = u32::try_from(n).unwrap_or(u32::MAX);
    match facet {
        "length" => facets.length = Some(n),
        "minLength" => facets.min_length = Some(n),
        "maxLength" => facets.max_length = Some(n),
        "totalDigits" => facets.total_digits = Some(small),
        _ => facets.fraction_digits = Some(small),
    }
}

/// The facets in effect agree with each other.
fn consistent(f: &Facets) -> R<()> {
    let fail = |c: &'static str, m: &str| Err(invalid(c, m.to_owned()));
    if let (Some(min), Some(max)) = (f.min_length, f.max_length)
        && min > max
    {
        return fail(
            "minLength-less-than-equal-to-maxLength",
            "minLength is greater than maxLength",
        );
    }
    if let Some(l) = f.length
        && (f.min_length.is_some_and(|m| m > l) || f.max_length.is_some_and(|m| m < l))
    {
        return fail(
            "length-minLength-maxLength",
            "length is outside minLength and maxLength",
        );
    }
    if let (Some(fr), Some(t)) = (f.fraction_digits, f.total_digits)
        && fr > t
    {
        return fail(
            "fractionDigits-totalDigits",
            "fractionDigits is greater than totalDigits",
        );
    }
    let pairs: [(
        &Option<AtomicValue>,
        &Option<AtomicValue>,
        bool,
        &'static str,
    ); 4] = [
        (
            &f.min_inclusive,
            &f.max_inclusive,
            true,
            "minInclusive-less-than-equal-to-maxInclusive",
        ),
        (
            &f.min_inclusive,
            &f.max_exclusive,
            false,
            "minInclusive-less-than-maxExclusive",
        ),
        (
            &f.min_exclusive,
            &f.max_inclusive,
            false,
            "minExclusive-less-than-maxInclusive",
        ),
        (
            &f.min_exclusive,
            &f.max_exclusive,
            true,
            "minExclusive-less-than-equal-to-maxExclusive",
        ),
    ];
    for (min, max, equal_ok, c) in pairs {
        if let (Some(min), Some(max)) = (min, max) {
            let ok = match order(min, max) {
                Some(Ordering::Less) => true,
                Some(Ordering::Equal) => equal_ok,
                _ => false,
            };
            if !ok {
                return fail(c, "the lower bound is above the upper bound");
            }
        }
    }
    Ok(())
}
