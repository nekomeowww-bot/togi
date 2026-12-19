use super::{Checker, ExprId, HirTypeId, IssueAt, PatternId, Type};

impl Checker<'_> {
  pub(super) fn process_let_stmt(
    &mut self,
    pattern: PatternId,
    init: ExprId,
    ty: Option<HirTypeId>,
    else_block: Option<ExprId>,
  ) {
    let annotation = ty.map(|ty_id| self.body_type(ty_id, false, IssueAt::BodyType(ty_id)));
    if let Some(else_id) = else_block {
      let _ = self.infer(else_id, Some(&Type::never()));
    }
    let subject = match &annotation {
      Some(ann) => {
        self.infer(init, Some(ann));
        ann.clone()
      },
      None => self.infer(init, None),
    };
    self.bind_pattern(pattern, subject.clone());
    if self.param_patterns.contains(&pattern) {
      self.check_refutable_parameter(pattern, &subject);
    }
  }
}
