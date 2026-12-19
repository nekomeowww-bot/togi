use std::collections::BTreeSet;

use togi_hir::{Body, TypeId};

use super::{
  lower::{Lowerer, parse_int_literal},
  types::{AxiomEntry, VClause, VFunction, VRefinement, VType},
};

/// Lowers a HIR type into the IR.
#[must_use]
pub fn lower_type(body: &Body, ty: Option<TypeId>) -> VType {
  let Some(ty) = ty else {
    return VType::Opaque("Unknown".to_owned());
  };
  match body.ty(ty) {
    togi_hir::Type::Reference { names, .. } => {
      let last = names.last().map_or("", String::as_str);
      match last {
        "Int" => VType::Int,
        "Bool" | "Boolean" => VType::Bool,
        "Number" | "Float" | "Real" | "Double" => VType::Real,
        _ => VType::Opaque(names.join("::")),
      }
    },
    togi_hir::Type::Refined(inner) => lower_type(body, Some(*inner)),
    togi_hir::Type::Union(types) => types.first().map_or_else(
      || VType::Opaque("Unknown".to_owned()),
      |first| lower_type(body, Some(*first)),
    ),
    togi_hir::Type::Literal(text) =>
      if text == "true" || text == "false" {
        VType::Bool
      } else if parse_int_literal(text).is_some() {
        VType::Int
      } else {
        VType::Opaque(text.clone())
      },
    togi_hir::Type::Unsupported { message } => VType::Opaque(message.clone()),
    togi_hir::Type::Tuple(_) | togi_hir::Type::Record(_) | togi_hir::Type::Function { .. } =>
      VType::Opaque("Unknown".to_owned()),
  }
}

/// Lowers one function body into a [`VFunction`].
///
/// Covers `#[requires]`, `#[ensures]`, refinements, and the
/// expression body, recording extern / effectful calls into
/// `axioms`. `pure_callees` are the names a call may target while
/// staying inside the pure fragment.
pub fn lower_function(
  file: &str,
  function: &str,
  body: &Body,
  pure_callees: &BTreeSet<String>,
  axioms: &mut Vec<AxiomEntry>,
) -> VFunction {
  let params: Vec<(String, VType)> = body
    .params
    .iter()
    .map(|param| (param.name.clone(), lower_type(body, param.ty)))
    .collect();
  let return_type = lower_type(body, body.return_type);
  let mut lowerer = Lowerer {
    file,
    function,
    pure_callees,
    axioms,
    substitutions: Vec::new(),
  };

  let has_effects = body
    .effects
    .as_ref()
    .is_some_and(|effects| !effects.is_empty());
  let (lowered_body, body_unsupported) = if has_effects {
    lowerer.axiom(function, "effectful function");
    (
      None,
      Some("effectful function is outside the pure SMT fragment".to_owned()),
    )
  } else {
    match lowerer.block(body, &body.statements, body.tail) {
      Ok(expr) => (Some(expr), None),
      Err(reason) => (None, Some(reason)),
    }
  };

  let lower_clause = |lowerer: &mut Lowerer, clause: &togi_hir::ContractClause, kind: &str| {
    lowerer.substitutions.clear();
    match lowerer.expr(body, clause.expr) {
      Ok(expr) => VClause {
        kind: kind.to_owned(),
        name: clause.name.clone(),
        expr: Some(expr),
        unsupported_reason: None,
      },
      Err(reason) => VClause {
        kind: kind.to_owned(),
        name: clause.name.clone(),
        expr: None,
        unsupported_reason: Some(reason),
      },
    }
  };
  let requires: Vec<VClause> = body
    .requires
    .iter()
    .map(|clause| lower_clause(&mut lowerer, clause, "requires"))
    .collect();
  let ensures: Vec<VClause> = body
    .ensures
    .iter()
    .map(|clause| lower_clause(&mut lowerer, clause, "ensures"))
    .collect();

  let refinements: Vec<VRefinement> = body
    .refinements
    .iter()
    .map(|guard| {
      let (target, is_return) = match guard.target {
        togi_hir::RefinementTarget::Param(index) => (
          params
            .get(index)
            .map_or_else(|| format!("param{index}"), |(name, _)| name.clone()),
          false,
        ),
        togi_hir::RefinementTarget::Return => ("result".to_owned(), true),
      };
      lowerer.substitutions = vec![("self".to_owned(), target.clone())];
      let (expr, unsupported_reason) = match lowerer.expr(body, guard.expr) {
        Ok(expr) => (Some(expr), None),
        Err(reason) => (None, Some(reason)),
      };
      lowerer.substitutions.clear();
      VRefinement {
        target,
        is_return,
        expr,
        unsupported_reason,
      }
    })
    .collect();

  VFunction {
    file: file.to_owned(),
    function: function.to_owned(),
    params,
    return_type,
    body: lowered_body,
    unsupported_reason: body_unsupported,
    requires,
    ensures,
    refinements,
  }
}
