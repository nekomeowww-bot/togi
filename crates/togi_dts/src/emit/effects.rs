use togi_types::{EffectApp, EffectRow, Type, TypeData};

/// Replaces an effect declaration's generic parameters with one
/// application's arguments, for inlining its handler shape.
pub(super) fn substitute_effect_args(
  ty: &Type,
  generic_params: &[String],
  args: &[Type],
  depth: usize,
) -> Type {
  if depth > 64 {
    return ty.clone();
  }
  match ty.data() {
    TypeData::Param { name, .. } => generic_params
      .iter()
      .position(|param| param == name)
      .and_then(|index| args.get(index))
      .cloned()
      .unwrap_or_else(|| ty.clone()),
    TypeData::Array(elem) => Type::array(substitute_effect_args(
      elem,
      generic_params,
      args,
      depth + 1,
    )),
    TypeData::Set(elem) => Type::set(substitute_effect_args(
      elem,
      generic_params,
      args,
      depth + 1,
    )),
    TypeData::Promise(elem) => Type::promise(substitute_effect_args(
      elem,
      generic_params,
      args,
      depth + 1,
    )),
    TypeData::Map(key, value) => Type::map(
      substitute_effect_args(key, generic_params, args, depth + 1),
      substitute_effect_args(value, generic_params, args, depth + 1),
    ),
    TypeData::Tuple(elems) => Type::tuple(
      elems
        .iter()
        .map(|elem| substitute_effect_args(elem, generic_params, args, depth + 1))
        .collect(),
    ),
    TypeData::Nominal {
      decl,
      args: ty_args,
      ..
    } => Type::nominal(
      decl.clone(),
      ty_args
        .iter()
        .map(|arg| substitute_effect_args(arg, generic_params, args, depth + 1))
        .collect(),
    ),
    TypeData::Record { fields, .. } => Type::record(
      fields
        .iter()
        .map(|(name, field_ty)| {
          (
            name.clone(),
            substitute_effect_args(field_ty, generic_params, args, depth + 1),
          )
        })
        .collect(),
    ),
    TypeData::Function {
      params,
      ret,
      effects,
    } => Type::function_with_effects(
      params
        .iter()
        .map(|param| substitute_effect_args(param, generic_params, args, depth + 1))
        .collect(),
      substitute_effect_args(ret, generic_params, args, depth + 1),
      EffectRow {
        effects: effects
          .effects
          .iter()
          .map(|app| EffectApp {
            decl: app.decl.clone(),
            name: app.name.clone(),
            args: app
              .args
              .iter()
              .map(|arg| substitute_effect_args(arg, generic_params, args, depth + 1))
              .collect(),
          })
          .collect(),
        vars: effects.vars.clone(),
      },
    ),
    TypeData::Union(members) => Type::new(TypeData::Union(
      members
        .iter()
        .map(|member| substitute_effect_args(member, generic_params, args, depth + 1))
        .collect(),
    )),
    _ => ty.clone(),
  }
}
