use super::{BTreeSet, Checker, EffectApp, EffectRow, RowTail, Type, TypeData};

impl Checker<'_> {
  /// Resolves inference variables (and merged row variables) in `ty`
  /// for a finished result: an unbound variable becomes `Unknown`, an
  /// unbound row variable an open tail.
  pub(super) fn prune(&self, ty: &Type) -> Type {
    self.prune_seen(ty, &mut BTreeSet::new(), true)
  }

  /// Like [`Self::prune`] but keeps unbound variables: the working
  /// resolution comparisons bind through.
  pub(super) fn resolve(&self, ty: &Type) -> Type {
    self.prune_seen(ty, &mut BTreeSet::new(), false)
  }

  pub(super) fn prune_seen(&self, ty: &Type, seen: &mut BTreeSet<u32>, finished: bool) -> Type {
    match ty.data() {
      TypeData::Var(id) => {
        if !seen.insert(*id) {
          return Type::unknown();
        }
        if let Some(bound) = self.subs.get(id) {
          let bound = self.prune_seen(bound, seen, finished);
          seen.remove(id);
          bound
        } else {
          seen.remove(id);
          if finished {
            Type::unknown()
          } else {
            ty.clone()
          }
        }
      },
      TypeData::Array(elem) => Type::array(self.prune_seen(elem, seen, finished)),
      TypeData::Map(key, value) => Type::map(
        self.prune_seen(key, seen, finished),
        self.prune_seen(value, seen, finished),
      ),
      TypeData::Set(elem) => Type::set(self.prune_seen(elem, seen, finished)),
      TypeData::Promise(inner) => Type::promise(self.prune_seen(inner, seen, finished)),
      TypeData::Tuple(elems) => Type::tuple(
        elems
          .iter()
          .map(|elem| self.prune_seen(elem, seen, finished))
          .collect(),
      ),
      TypeData::Function {
        params,
        ret,
        effects,
      } => self.prune_function(params, ret, effects, seen, finished),
      TypeData::Record { fields, tail } => self.prune_record(fields, *tail, seen, finished),
      TypeData::Nominal { decl, name, args } => Type::new(TypeData::Nominal {
        decl: decl.clone(),
        name: name.clone(),
        args: args
          .iter()
          .map(|arg| self.prune_seen(arg, seen, finished))
          .collect(),
      }),
      TypeData::Union(members) => Type::new(TypeData::Union(
        members
          .iter()
          .map(|member| self.prune_seen(member, seen, finished))
          .collect(),
      )),
      _ => ty.clone(),
    }
  }

  pub(super) fn prune_record(
    &self,
    fields: &[(String, Type)],
    tail: RowTail,
    seen: &mut BTreeSet<u32>,
    finished: bool,
  ) -> Type {
    let mut merged: Vec<(String, Type)> = fields
      .iter()
      .map(|(name, field_ty)| (name.clone(), self.prune_seen(field_ty, seen, finished)))
      .collect();
    let pruned_tail = match tail {
      RowTail::Closed | RowTail::Open => tail,
      RowTail::Var(id) => self.subs.get(&id).map_or(
        if finished {
          RowTail::Open
        } else {
          RowTail::Var(id)
        },
        |bound| {
          if let TypeData::Record {
            fields: bound_fields,
            tail: bound_tail,
          } = bound.data()
          {
            for (name, field_ty) in bound_fields {
              if !merged.iter().any(|(existing, _)| existing == name) {
                merged.push((name.clone(), self.prune_seen(field_ty, seen, finished)));
              }
            }
            match bound_tail {
              RowTail::Var(inner) => RowTail::Var(*inner),
              other => *other,
            }
          } else {
            RowTail::Open
          }
        },
      ),
    };
    Type::new(TypeData::Record {
      fields: merged,
      tail: pruned_tail,
    })
  }

  pub(super) fn prune_function(
    &self,
    params: &[Type],
    ret: &Type,
    effects: &EffectRow,
    seen: &mut BTreeSet<u32>,
    finished: bool,
  ) -> Type {
    Type::new(TypeData::Function {
      params: params
        .iter()
        .map(|param| self.prune_seen(param, seen, finished))
        .collect(),
      ret: Box::new(self.prune_seen(ret, seen, finished)),
      effects: if finished {
        self.prune_row(effects)
      } else {
        // Working resolution keeps row variables convertible: expand
        // bound ones but keep unbound variables in place.
        let resolved = self.resolve_row(effects);
        EffectRow {
          effects: resolved
            .effects
            .iter()
            .map(|app| EffectApp {
              decl: app.decl.clone(),
              name: app.name.clone(),
              args: app
                .args
                .iter()
                .map(|arg| self.prune_seen(arg, seen, finished))
                .collect(),
            })
            .collect(),
          vars: resolved.vars.clone(),
        }
      },
    })
  }

  pub(super) fn occurs(&self, id: u32, ty: &Type, depth: usize) -> bool {
    if depth > 64 {
      return true;
    }
    let pruned_ref = ty.clone();
    match pruned_ref.data() {
      TypeData::Var(other) =>
        *other == id
          || self
            .subs
            .get(other)
            .is_some_and(|bound| self.occurs(id, bound, depth + 1)),
      TypeData::Array(elem) | TypeData::Set(elem) | TypeData::Promise(elem) =>
        self.occurs(id, elem, depth + 1),
      TypeData::Map(a, b) => self.occurs(id, a, depth + 1) || self.occurs(id, b, depth + 1),
      TypeData::Tuple(elems) => elems.iter().any(|elem| self.occurs(id, elem, depth + 1)),
      TypeData::Function {
        params,
        ret,
        effects,
      } =>
        params.iter().any(|param| self.occurs(id, param, depth + 1))
          || self.occurs(id, ret, depth + 1)
          || effects
            .effects
            .iter()
            .any(|app| app.args.iter().any(|arg| self.occurs(id, arg, depth + 1))),
      TypeData::Record { fields, .. } => fields
        .iter()
        .any(|(_, field_ty)| self.occurs(id, field_ty, depth + 1)),
      TypeData::Nominal { args, .. } => args.iter().any(|arg| self.occurs(id, arg, depth + 1)),
      TypeData::Union(members) => members
        .iter()
        .any(|member| self.occurs(id, member, depth + 1)),
      _ => false,
    }
  }

  pub(super) fn bind_var(&mut self, id: u32, ty: &Type) -> bool {
    if self.occurs(id, ty, 0) {
      return false;
    }
    self.subs.insert(id, ty.clone());
    true
  }
}
