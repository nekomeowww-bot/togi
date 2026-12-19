use super::{BTreeMap, Checker, EffectApp, EffectRow, Type, TypeData};

impl Checker<'_> {
  /// Maps a declaration's generic parameters to fresh variables (or to
  /// `given` arguments when supplied).
  pub(super) fn instantiate_params(
    &mut self,
    owner: &str,
    names: &[String],
    given: &[Type],
  ) -> BTreeMap<(String, u32), Type> {
    let mut map = BTreeMap::new();
    for (index, _name) in names.iter().enumerate() {
      let key = (owner.to_owned(), u32::try_from(index).unwrap_or(u32::MAX));
      let ty = given.get(index).cloned().unwrap_or_else(|| self.fresh());
      map.insert(key, ty);
    }
    map
  }

  pub(super) fn instantiate_fields(
    &mut self,
    owner: &str,
    names: &[String],
    given: &[Type],
  ) -> BTreeMap<(String, u32), Type> {
    self.instantiate_params(owner, names, given)
  }

  /// Substitutes generic parameters in `ty` by `map`.
  pub(super) fn subst_params(map: &BTreeMap<(String, u32), Type>, ty: &Type) -> Type {
    match ty.data() {
      TypeData::Param { owner, index, .. } => map
        .get(&(owner.clone(), *index))
        .cloned()
        .unwrap_or_else(|| ty.clone()),
      TypeData::Array(elem) => Type::array(Self::subst_params(map, elem)),
      TypeData::Set(elem) => Type::set(Self::subst_params(map, elem)),
      TypeData::Promise(inner) => Type::promise(Self::subst_params(map, inner)),
      TypeData::Map(key, value) =>
        Type::map(Self::subst_params(map, key), Self::subst_params(map, value)),
      TypeData::Tuple(elems) => Type::tuple(
        elems
          .iter()
          .map(|elem| Self::subst_params(map, elem))
          .collect(),
      ),
      TypeData::Function {
        params,
        ret,
        effects,
      } => Type::new(TypeData::Function {
        params: params
          .iter()
          .map(|param| Self::subst_params(map, param))
          .collect(),
        ret: Box::new(Self::subst_params(map, ret)),
        effects: EffectRow {
          effects: effects
            .effects
            .iter()
            .map(|app| EffectApp {
              decl: app.decl.clone(),
              name: app.name.clone(),
              args: app
                .args
                .iter()
                .map(|arg| Self::subst_params(map, arg))
                .collect(),
            })
            .collect(),
          vars: effects.vars.clone(),
        },
      }),
      TypeData::Record { fields, tail } => Type::new(TypeData::Record {
        fields: fields
          .iter()
          .map(|(name, field_ty)| (name.clone(), Self::subst_params(map, field_ty)))
          .collect(),
        tail: *tail,
      }),
      TypeData::Nominal { decl, name, args } => Type::new(TypeData::Nominal {
        decl: decl.clone(),
        name: name.clone(),
        args: args
          .iter()
          .map(|arg| Self::subst_params(map, arg))
          .collect(),
      }),
      TypeData::Union(members) => Type::new(TypeData::Union(
        members
          .iter()
          .map(|member| Self::subst_params(map, member))
          .collect(),
      )),
      _ => ty.clone(),
    }
  }

  pub(super) fn instantiate_with(
    &mut self,
    map: &mut BTreeMap<(String, u32), Type>,
    only_owner: &str,
    ty: &Type,
  ) -> Type {
    match ty.data() {
      TypeData::Param { owner, index, .. } if owner == only_owner => map
        .entry((owner.clone(), *index))
        .or_insert_with(|| self.fresh())
        .clone(),
      TypeData::Array(elem) => {
        let elem = self.instantiate_with(map, only_owner, elem);
        Type::array(elem)
      },
      TypeData::Set(elem) => {
        let elem = self.instantiate_with(map, only_owner, elem);
        Type::set(elem)
      },
      TypeData::Promise(inner) => {
        let inner = self.instantiate_with(map, only_owner, inner);
        Type::promise(inner)
      },
      TypeData::Map(key, value) => {
        let key = self.instantiate_with(map, only_owner, key);
        let value = self.instantiate_with(map, only_owner, value);
        Type::map(key, value)
      },
      TypeData::Tuple(elems) => {
        let lowered: Vec<Type> = elems
          .iter()
          .map(|elem| self.instantiate_with(map, only_owner, elem))
          .collect();
        Type::tuple(lowered)
      },
      TypeData::Function {
        params,
        ret,
        effects,
      } => {
        let lowered_params: Vec<Type> = params
          .iter()
          .map(|param| self.instantiate_with(map, only_owner, param))
          .collect();
        let lowered_ret = self.instantiate_with(map, only_owner, ret);
        let owners = vec![only_owner.to_owned()];
        let lowered_effects = self.instantiate_effect_row(effects, &owners, map);
        Type::new(TypeData::Function {
          params: lowered_params,
          ret: Box::new(lowered_ret),
          effects: lowered_effects,
        })
      },
      TypeData::Record { fields, tail } => {
        let lowered: Vec<(String, Type)> = fields
          .iter()
          .map(|(name, field_ty)| {
            (
              name.clone(),
              self.instantiate_with(map, only_owner, field_ty),
            )
          })
          .collect();
        Type::new(TypeData::Record {
          fields: lowered,
          tail: *tail,
        })
      },
      TypeData::Nominal { decl, name, args } => {
        let lowered: Vec<Type> = args
          .iter()
          .map(|arg| self.instantiate_with(map, only_owner, arg))
          .collect();
        Type::new(TypeData::Nominal {
          decl: decl.clone(),
          name: name.clone(),
          args: lowered,
        })
      },
      TypeData::Union(members) => {
        let lowered: Vec<Type> = members
          .iter()
          .map(|member| self.instantiate_with(map, only_owner, member))
          .collect();
        Type::new(TypeData::Union(lowered))
      },
      _ => ty.clone(),
    }
  }
}
