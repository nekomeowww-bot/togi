use std::fmt;

use super::{Type, TypeData};

impl fmt::Display for Type {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self.data() {
      TypeData::Never => f.write_str("Never"),
      TypeData::Unknown | TypeData::Var(_) => f.write_str("Unknown"),
      TypeData::Extern => f.write_str("Extern"),
      TypeData::Unit => f.write_str("()"),
      TypeData::Bool => f.write_str("Bool"),
      TypeData::Number => f.write_str("Number"),
      TypeData::Int => f.write_str("Int"),
      TypeData::BigInt => f.write_str("BigInt"),
      TypeData::Str => f.write_str("String"),
      TypeData::Array(elem) => write!(f, "Array<{elem}>"),
      TypeData::Map(key, value) => write!(f, "Map<{key}, {value}>"),
      TypeData::Set(elem) => write!(f, "Set<{elem}>"),
      TypeData::Promise(inner) => write!(f, "Promise<{inner}>"),
      TypeData::Tuple(elems) => {
        f.write_str("(")?;
        for (index, elem) in elems.iter().enumerate() {
          if index > 0 {
            f.write_str(", ")?;
          }
          write!(f, "{elem}")?;
        }
        if elems.len() == 1 {
          f.write_str(",")?;
        }
        f.write_str(")")
      },
      TypeData::Function {
        params,
        ret,
        effects,
      } => {
        f.write_str("fn(")?;
        for (index, param) in params.iter().enumerate() {
          if index > 0 {
            f.write_str(", ")?;
          }
          write!(f, "{param}")?;
        }
        write!(f, ") -> {ret}")?;
        if !effects.is_empty() {
          write!(f, " with {}", effects.display())?;
        }
        Ok(())
      },
      TypeData::Record { fields, .. } => {
        f.write_str("{ ")?;
        for (index, (name, ty)) in fields.iter().enumerate() {
          if index > 0 {
            f.write_str(", ")?;
          }
          write!(f, "{name}: {ty}")?;
        }
        f.write_str(" }")
      },
      TypeData::Nominal { name, args, .. } => {
        f.write_str(name)?;
        if !args.is_empty() {
          f.write_str("<")?;
          for (index, arg) in args.iter().enumerate() {
            if index > 0 {
              f.write_str(", ")?;
            }
            write!(f, "{arg}")?;
          }
          f.write_str(">")?;
        }
        Ok(())
      },
      TypeData::Param { name, .. } => f.write_str(name),
      TypeData::Literal(text) => f.write_str(text),
      TypeData::Union(members) => {
        for (index, member) in members.iter().enumerate() {
          if index > 0 {
            f.write_str(" | ")?;
          }
          write!(f, "{member}")?;
        }
        Ok(())
      },
    }
  }
}
