//! What the evaluator holds, in the form that crosses from one thread to
//! another (decision `values-per-thread`).
//!
//! A value of the data model belongs to the thread that works with it,
//! and so does whatever of the evaluator holds values: the variables an
//! inline function closes over, a focus, the body of a function item.
//! Each has a form here made of what may be shared, built on the thread
//! that has the value and read on the one that takes it.

use std::any::Any;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use urdr_xdm::{
    AtomicType, FunctionBody, Reading, Sending, SentFunctionBody, SentItem, SentSequence,
};
use urdr_xq_functions::BuiltinFunction;
use urdr_xq_plan::InlineFunction;

use crate::eval::{Env, Focus, Frame, Home};
use crate::functions::{Callable, Signature};
use crate::{DynamicContext, VarName};

/// Local variable bindings, as they cross threads: the same list, of
/// sent values.
#[derive(Clone, Default)]
pub(crate) struct SentEnv(Option<Arc<SentFrame>>);

struct SentFrame {
    id: u32,
    value: SentSequence,
    next: SentEnv,
}

impl Env {
    /// The bindings in the form that crosses threads. Two lists that
    /// share a tail share it in that form too, if sent in one `sending`.
    pub(crate) fn to_sent<'a>(&'a self, sending: &mut Sending<'a>) -> SentEnv {
        // The frames not sent yet, innermost first; a list may be long,
        // so it is walked, not descended.
        let mut frames: Vec<&'a Arc<Frame>> = Vec::new();
        let mut sent = SentEnv(None);
        let mut next = &self.0;
        while let Some(frame) = next {
            if Arc::strong_count(frame) > 1
                && let Some(kept) = sending.kept::<Frame, SentEnv>(frame)
            {
                sent = kept;
                break;
            }
            frames.push(frame);
            next = &frame.next.0;
        }
        for frame in frames.into_iter().rev() {
            sent = SentEnv(Some(Arc::new(SentFrame {
                id: frame.id,
                value: frame.value.to_sent_in(sending),
                next: sent,
            })));
            if Arc::strong_count(frame) > 1 {
                sending.keep::<Frame, _>(frame, sent.clone());
            }
        }
        sent
    }
}

impl SentEnv {
    /// The bindings, for the thread that calls this.
    pub(crate) fn to_local<'a>(&'a self, reading: &mut Reading<'a>) -> Env {
        let mut frames: Vec<&'a Arc<SentFrame>> = Vec::new();
        let mut local = Env::default();
        let mut next = &self.0;
        while let Some(frame) = next {
            if Arc::strong_count(frame) > 1
                && let Some(kept) = reading.kept::<SentFrame, Env>(frame)
            {
                local = kept;
                break;
            }
            frames.push(frame);
            next = &frame.next.0;
        }
        for frame in frames.into_iter().rev() {
            local = local.bind(frame.id, frame.value.to_local_in(reading));
            if Arc::strong_count(frame) > 1 {
                reading.keep::<SentFrame, _>(frame, local.clone());
            }
        }
        local
    }
}

/// A focus, as it crosses threads.
#[derive(Clone)]
pub(crate) struct SentFocus {
    item: SentItem,
    position: usize,
    size: Option<usize>,
}

impl Focus {
    /// The focus in the form that crosses threads.
    pub(crate) fn to_sent<'a>(&'a self, sending: &mut Sending<'a>) -> SentFocus {
        SentFocus {
            item: self.item.to_sent_in(sending),
            position: self.position,
            size: self.size,
        }
    }
}

impl SentFocus {
    /// The focus, for the thread that calls this.
    pub(crate) fn to_local<'a>(&'a self, reading: &mut Reading<'a>) -> Focus {
        Focus {
            item: self.item.to_local_in(reading),
            position: self.position,
            size: self.size,
        }
    }
}

/// What a function item runs ([`Callable`]), as it crosses threads.
enum SentCallable {
    Builtin(&'static BuiltinFunction),
    User(Home, usize, Arc<Signature>),
    Closure(Arc<InlineFunction>, SentEnv, Home, Option<bool>),
    Partial(SentItem, Vec<Option<Vec<SentItem>>>),
    Focused(
        &'static BuiltinFunction,
        Option<SentFocus>,
        Option<Arc<urdr_xq_plan::StaticScope>>,
    ),
    Constructor(AtomicType),
    ErrorConstructor,
    Coerced(SentItem, Arc<Signature>),
    ListConstructor(AtomicType),
    SchemaConstructor(urdr_xq_plan::SchemaTypeRef),
    RandomNext(u64),
    RandomPermute(u64),
}

impl FunctionBody for Callable {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn to_sent<'a>(&'a self, sending: &mut Sending<'a>) -> Arc<dyn SentFunctionBody> {
        Arc::new(match self {
            Callable::Builtin(f) => SentCallable::Builtin(f),
            Callable::User(home, index, signature) => {
                SentCallable::User(*home, *index, Arc::clone(signature))
            }
            Callable::Closure(inline, env, home, needs) => SentCallable::Closure(
                Arc::clone(inline),
                env.to_sent(sending),
                *home,
                needs.get().copied(),
            ),
            Callable::Partial(base, fixed) => SentCallable::Partial(
                base.to_sent_in(sending),
                fixed
                    .iter()
                    .map(|argument| {
                        argument
                            .as_ref()
                            .map(|items| items.iter().map(|i| i.to_sent_in(sending)).collect())
                    })
                    .collect(),
            ),
            Callable::Focused(f, focus, scope) => SentCallable::Focused(
                f,
                focus.as_ref().map(|focus| focus.to_sent(sending)),
                scope.clone(),
            ),
            Callable::Constructor(t) => SentCallable::Constructor(*t),
            Callable::ErrorConstructor => SentCallable::ErrorConstructor,
            Callable::Coerced(inner, signature) => {
                SentCallable::Coerced(inner.to_sent_in(sending), Arc::clone(signature))
            }
            Callable::ListConstructor(t) => SentCallable::ListConstructor(*t),
            Callable::SchemaConstructor(t) => SentCallable::SchemaConstructor(t.clone()),
            Callable::RandomNext(state) => SentCallable::RandomNext(*state),
            Callable::RandomPermute(state) => SentCallable::RandomPermute(*state),
        })
    }
}

impl SentFunctionBody for SentCallable {
    fn to_local<'a>(&'a self, reading: &mut Reading<'a>) -> Rc<dyn FunctionBody> {
        Rc::new(match self {
            SentCallable::Builtin(f) => Callable::Builtin(f),
            SentCallable::User(home, index, signature) => {
                Callable::User(*home, *index, Arc::clone(signature))
            }
            SentCallable::Closure(inline, env, home, needs) => Callable::Closure(
                Arc::clone(inline),
                env.to_local(reading),
                *home,
                needs.map(OnceLock::from).unwrap_or_default(),
            ),
            SentCallable::Partial(base, fixed) => Callable::Partial(
                base.to_local_in(reading),
                fixed
                    .iter()
                    .map(|argument| {
                        argument
                            .as_ref()
                            .map(|items| items.iter().map(|i| i.to_local_in(reading)).collect())
                    })
                    .collect(),
            ),
            SentCallable::Focused(f, focus, scope) => Callable::Focused(
                f,
                focus.as_ref().map(|focus| focus.to_local(reading)),
                scope.clone(),
            ),
            SentCallable::Constructor(t) => Callable::Constructor(*t),
            SentCallable::ErrorConstructor => Callable::ErrorConstructor,
            SentCallable::Coerced(inner, signature) => {
                Callable::Coerced(inner.to_local_in(reading), Arc::clone(signature))
            }
            SentCallable::ListConstructor(t) => Callable::ListConstructor(*t),
            SentCallable::SchemaConstructor(t) => Callable::SchemaConstructor(t.clone()),
            SentCallable::RandomNext(state) => Callable::RandomNext(*state),
            SentCallable::RandomPermute(state) => Callable::RandomPermute(*state),
        })
    }
}

/// A dynamic context, as it crosses threads: the context item and the
/// values of the variables in their sent form, and everything else as it
/// is, since the rest is the host's and shared by every thread already.
pub(crate) struct SentContext {
    context_item: Option<SentItem>,
    variables: Vec<(VarName, SentSequence)>,
    /// The rest of the context.
    rest: Rest,
}

/// What a dynamic context holds besides values.
struct Rest {
    implicit_timezone: i16,
    current_datetime: Option<urdr_xdm::DateTime>,
    index: Option<Arc<dyn crate::IndexResults>>,
    documents: Option<Arc<dyn crate::AvailableDocuments>>,
    document_sets: Vec<Arc<dyn crate::AvailableDocuments>>,
    interrupt: crate::Interrupt,
    max_call_depth: Option<usize>,
    decimal_formats: Vec<urdr_xq_plan::DecimalFormatDecl>,
    modules: Option<Arc<dyn crate::ModuleSource>>,
    transformer: Option<Arc<dyn crate::Transformer>>,
    default_language: Option<String>,
    xml11: bool,
    version: urdr_xq_syntax::Version,
    xpath1_compatibility: bool,
    old_evaluation: bool,
    cores: Option<std::num::NonZeroUsize>,
    shared_cores: Option<Arc<crate::SharedCores>>,
    cores_from: Option<u64>,
    trace: Option<Arc<dyn crate::TraceSink>>,
    validation_schemas: Vec<Arc<urdr_xml_validate::xsd::Schema>>,
    error_places: Option<Arc<dyn crate::ErrorPlaces>>,
    expression_namespaces: Option<Arc<dyn crate::ExpressionNamespaces>>,
}

impl SentContext {
    /// `context` in the form that crosses threads.
    pub(crate) fn of<'a>(context: &'a DynamicContext, sending: &mut Sending<'a>) -> Self {
        // Every field by name: one added to the context is missed here
        // by the compiler, not by a thread that then runs without it.
        let DynamicContext {
            context_item,
            implicit_timezone,
            current_datetime,
            variables,
            index,
            documents,
            document_sets,
            interrupt,
            max_call_depth,
            decimal_formats,
            modules,
            transformer,
            default_language,
            xml11,
            version,
            xpath1_compatibility,
            old_evaluation,
            cores,
            shared_cores,
            cores_from,
            trace,
            validation_schemas,
            error_places,
            expression_namespaces,
        } = context;
        SentContext {
            context_item: context_item.as_ref().map(|i| i.to_sent_in(sending)),
            variables: variables
                .iter()
                .map(|(name, value)| (name.clone(), value.to_sent_in(sending)))
                .collect(),
            rest: Rest {
                implicit_timezone: *implicit_timezone,
                current_datetime: *current_datetime,
                index: index.clone(),
                documents: documents.clone(),
                document_sets: document_sets.clone(),
                interrupt: interrupt.clone(),
                max_call_depth: *max_call_depth,
                decimal_formats: decimal_formats.clone(),
                modules: modules.clone(),
                transformer: transformer.clone(),
                default_language: default_language.clone(),
                xml11: *xml11,
                version: *version,
                xpath1_compatibility: *xpath1_compatibility,
                old_evaluation: *old_evaluation,
                cores: *cores,
                shared_cores: shared_cores.clone(),
                cores_from: *cores_from,
                trace: trace.clone(),
                validation_schemas: validation_schemas.clone(),
                error_places: error_places.clone(),
                expression_namespaces: expression_namespaces.clone(),
            },
        }
    }

    /// The context, for the thread that calls this.
    pub(crate) fn to_local<'a>(&'a self, reading: &mut Reading<'a>) -> DynamicContext {
        let rest = &self.rest;
        DynamicContext {
            context_item: self.context_item.as_ref().map(|i| i.to_local_in(reading)),
            variables: self
                .variables
                .iter()
                .map(|(name, value)| (name.clone(), value.to_local_in(reading)))
                .collect(),
            implicit_timezone: rest.implicit_timezone,
            current_datetime: rest.current_datetime,
            index: rest.index.clone(),
            documents: rest.documents.clone(),
            document_sets: rest.document_sets.clone(),
            interrupt: rest.interrupt.clone(),
            max_call_depth: rest.max_call_depth,
            decimal_formats: rest.decimal_formats.clone(),
            modules: rest.modules.clone(),
            transformer: rest.transformer.clone(),
            default_language: rest.default_language.clone(),
            xml11: rest.xml11,
            version: rest.version,
            xpath1_compatibility: rest.xpath1_compatibility,
            old_evaluation: rest.old_evaluation,
            cores: rest.cores,
            shared_cores: rest.shared_cores.clone(),
            cores_from: rest.cores_from,
            trace: rest.trace.clone(),
            validation_schemas: rest.validation_schemas.clone(),
            error_places: rest.error_places.clone(),
            expression_namespaces: rest.expression_namespaces.clone(),
        }
    }
}
