use super::{BTreeMap, Checker, ExprId, ForIterable, PatternId, Type};

impl Checker<'_> {
  pub(super) fn process_for(&mut self, pattern: PatternId, iterable: &ForIterable, body: ExprId) {
    let elem = match iterable {
      ForIterable::Range { start, end, .. } => {
        let start_ty = self.infer(*start, None);
        let end_ty = self.infer(*end, None);
        self.check_int(*start, &start_ty);
        self.check_int(*end, &end_ty);
        Type::int()
      },
      ForIterable::Expr(id) => {
        let iterated = self.infer(*id, None);
        self.iter_elem_type(&iterated)
      },
    };
    self.scopes.push(BTreeMap::new());
    self.bind_pattern(pattern, elem);
    let _ = self.infer(body, None);
    self.scopes.pop();
  }
}
