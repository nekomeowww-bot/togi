use super::{
  Checker,
  CtorId,
  CtorPat,
  Pat,
  Type,
  TypeData,
  ctor_arg_mins,
  default_matrix,
  is_wildcard_pat,
  signature_covers,
  specialize_array_pat,
  specialize_matrix,
};

impl Checker<'_> {
  #[allow(clippy::too_many_lines, reason = "one arm per query-head shape")]
  pub(super) fn useful_inner(
    &mut self,
    matrix: &[Vec<Pat>],
    query: &[Pat],
    tys: &[Type],
    mins: &[usize],
    depth: usize,
  ) -> Option<Vec<Pat>> {
    if depth > 256 {
      return Some(query.iter().map(|_| Pat::Wildcard).collect());
    }
    // A row of wildcards in every column matches every value `query`
    // could match. Besides being sound, this shortcut is what keeps
    // the check terminating on recursive types (`Array<Array<…>>`
    // columns recur under wildcard splitting).
    if matrix
      .iter()
      .any(|row| row.len() == query.len() && row.iter().all(is_wildcard_pat))
    {
      return None;
    }
    let Some((first_ty, rest_tys)) = tys.split_first() else {
      return if matrix.is_empty() {
        Some(Vec::new())
      } else {
        None
      };
    };
    let first_min = mins.first().copied().unwrap_or(0);
    let rest_mins: &[usize] = mins.get(1 ..).unwrap_or(&[]);
    let Some((first, rest)) = query.split_first() else {
      return if matrix.is_empty() {
        Some(Vec::new())
      } else {
        None
      };
    };
    match first {
      Pat::Never => None,
      Pat::Or(alternatives) => {
        for alternative in alternatives {
          let mut query2: Vec<Pat> = vec![alternative.clone()];
          query2.extend(rest.iter().cloned());
          if let Some(witness) = self.useful(matrix, &query2, tys, mins, depth + 1) {
            return Some(witness);
          }
        }
        None
      },
      Pat::Ctor(ctor) => {
        let specialized = specialize_matrix(matrix, &ctor.id, ctor.args.len());
        let mut query2: Vec<Pat> = ctor.args.clone();
        query2.extend(rest.iter().cloned());
        let mut tys2: Vec<Type> = ctor.arg_types.clone();
        while tys2.len() < ctor.args.len() {
          tys2.push(Type::extern_());
        }
        tys2.extend(rest_tys.iter().cloned());
        let mut mins2 = ctor_arg_mins(&ctor.id, ctor.args.len());
        mins2.extend(rest_mins.iter().copied());
        let witness = self.useful(&specialized, &query2, &tys2, &mins2, depth + 1)?;
        let (ctor_args, rest_witness) = witness.split_at(ctor.args.len().min(witness.len()));
        let mut ctor_witness = ctor.clone();
        ctor_witness.args = ctor_args.to_vec();
        let mut out = vec![Pat::Ctor(ctor_witness)];
        out.extend(rest_witness.iter().cloned());
        Some(out)
      },
      Pat::Array(ap) => {
        let mut column: Vec<Pat> = matrix
          .iter()
          .filter_map(|row| row.first().cloned())
          .collect();
        column.push(first.clone());
        let elem_ty = match first_ty.data() {
          TypeData::Array(elem) => (**elem).clone(),
          _ => Type::unknown(),
        };
        let domain = Self::array_domain(elem_ty, &column, first_min);
        for ctor in &domain.ctors {
          let Some(args) = specialize_array_pat(ap, &ctor.id) else {
            continue;
          };
          let specialized = specialize_matrix(matrix, &ctor.id, ctor.arg_types.len());
          let mut query2 = args;
          query2.extend(rest.iter().cloned());
          let mut tys2 = ctor.arg_types.clone();
          tys2.extend(rest_tys.iter().cloned());
          let mut mins2 = ctor_arg_mins(&ctor.id, ctor.arg_types.len());
          mins2.extend(rest_mins.iter().copied());
          if let Some(witness) = self.useful(&specialized, &query2, &tys2, &mins2, depth + 1)
            && let Some((ctor_args, rest_witness)) = witness.split_at_checked(ctor.arg_types.len())
          {
            let mut out = vec![Pat::Ctor(CtorPat {
              id: ctor.id.clone(),
              args: ctor_args.to_vec(),
              arg_names: ctor.arg_names.clone(),
              arg_types: ctor.arg_types.clone(),
            })];
            out.extend(rest_witness.iter().cloned());
            return Some(out);
          }
        }
        None
      },
      Pat::Wildcard => {
        let column: Vec<Pat> = matrix
          .iter()
          .filter_map(|row| row.first().cloned())
          .collect();
        let domain = self.domain_for(first_ty, &column, first_min);
        if domain.complete_possible
          && domain
            .ctors
            .iter()
            .all(|ctor| signature_covers(matrix, ctor))
        {
          for ctor in &domain.ctors {
            let specialized = specialize_matrix(matrix, &ctor.id, ctor.arg_types.len());
            let mut query2: Vec<Pat> = ctor.arg_types.iter().map(|_| Pat::Wildcard).collect();
            query2.extend(rest.iter().cloned());
            let mut tys2 = ctor.arg_types.clone();
            tys2.extend(rest_tys.iter().cloned());
            let mut mins2 = ctor_arg_mins(&ctor.id, ctor.arg_types.len());
            mins2.extend(rest_mins.iter().copied());
            if let Some(witness) = self.useful(&specialized, &query2, &tys2, &mins2, depth + 1)
              && let Some((ctor_args, rest_witness)) =
                witness.split_at_checked(ctor.arg_types.len())
            {
              let mut out = vec![Pat::Ctor(CtorPat {
                id: ctor.id.clone(),
                args: ctor_args.to_vec(),
                arg_names: ctor.arg_names.clone(),
                arg_types: ctor.arg_types.clone(),
              })];
              out.extend(rest_witness.iter().cloned());
              return Some(out);
            }
          }
          return None;
        }
        // Incomplete signature: the default matrix decides, and a
        // missing constructor (or `_` for open domains) is the
        // witness head.
        let default = default_matrix(matrix);
        let witness = self.useful(&default, rest, rest_tys, rest_mins, depth + 1)?;
        let head = if domain.complete_possible {
          domain
            .ctors
            .iter()
            .find(|ctor| !signature_covers(matrix, ctor))
            .map_or(Pat::Wildcard, |missing| {
              Pat::Ctor(CtorPat {
                id: missing.id.clone(),
                args: missing.arg_types.iter().map(|_| Pat::Wildcard).collect(),
                arg_names: missing.arg_names.clone(),
                arg_types: missing.arg_types.clone(),
              })
            })
        } else {
          Pat::Wildcard
        };
        let mut out = vec![head];
        out.extend(witness);
        Some(out)
      },
      Pat::Lit(key) => {
        let ctor_id = CtorId::Lit(key.clone());
        let specialized = specialize_matrix(matrix, &ctor_id, 0);
        let witness = self.useful(&specialized, rest, rest_tys, rest_mins, depth + 1)?;
        let mut out = vec![first.clone()];
        out.extend(witness);
        Some(out)
      },
      Pat::Opaque => {
        let default = default_matrix(matrix);
        let witness = self.useful(&default, rest, rest_tys, rest_mins, depth + 1)?;
        let mut out = vec![Pat::Opaque];
        out.extend(witness);
        Some(out)
      },
    }
  }
}
