//! Conversions between byte offsets and LSP UTF-16 positions.

use togi_syntax::TextRange;

fn to_u32(value: usize) -> u32 {
  u32::try_from(value).unwrap_or(u32::MAX)
}

/// The LSP position (`line`, `character` in UTF-16 code units) of the
/// byte `offset` in `text`. Offsets past the text, or inside a multi-byte
/// character, clamp to the nearest preceding character boundary.
#[must_use]
pub fn offset_to_position(text: &str, offset: u32) -> (u32, u32) {
  let offset = (offset as usize).min(text.len());
  let prefix = floor_char_boundary(text, offset);
  let up_to = &text[.. prefix];
  let line = up_to.bytes().filter(|&b| b == b'\n').count();
  let line_start = up_to.rfind('\n').map_or(0, |index| index + 1);
  let character: usize = up_to[line_start ..].chars().map(char::len_utf16).sum();
  (to_u32(line), to_u32(character))
}

/// The byte offset of the LSP position (`line`, `character` in UTF-16
/// code units) in `text`, clamped to the text.
#[must_use]
pub fn position_to_offset(text: &str, line: u32, character: u32) -> usize {
  let mut current_line = 0u32;
  let mut line_start = 0usize;
  for (index, byte) in text.bytes().enumerate() {
    if current_line == line {
      break;
    }
    if byte == b'\n' {
      current_line += 1;
      line_start = index + 1;
      if current_line == line {
        break;
      }
    }
  }
  if current_line < line {
    return text.len();
  }
  let mut remaining = character;
  let mut offset = line_start;
  for ch in text[line_start ..].chars() {
    if ch == '\n' || remaining == 0 {
      break;
    }
    let width = to_u32(ch.len_utf16());
    if width > remaining {
      break;
    }
    remaining -= width;
    offset += ch.len_utf8();
  }
  offset
}

/// The LSP range of a byte range in `text`.
#[must_use]
pub fn range_positions(text: &str, range: TextRange) -> ((u32, u32), (u32, u32)) {
  (
    offset_to_position(text, u32::from(range.start())),
    offset_to_position(text, u32::from(range.end())),
  )
}

/// The word (identifier) at or just before `offset`: its text and byte
/// range. `None` when neither neighbouring character is a word character.
#[must_use]
pub fn identifier_at(text: &str, offset: usize) -> Option<(String, usize, usize)> {
  let offset = offset.min(text.len());
  let start_at = if text[offset ..].chars().next().is_some_and(is_word_char) {
    offset
  } else if offset > 0 {
    let before = floor_char_boundary(text, offset - 1);
    if text[before ..].chars().next().is_some_and(is_word_char) {
      before
    } else {
      return None;
    }
  } else {
    return None;
  };
  let mut start = start_at;
  while start > 0 {
    let before = floor_char_boundary(text, start - 1);
    if text[before ..].chars().next().is_some_and(is_word_char) {
      start = before;
    } else {
      break;
    }
  }
  let mut end = start_at;
  while end < text.len() {
    let ch = text[end ..].chars().next()?;
    if is_word_char(ch) {
      end += ch.len_utf8();
    } else {
      break;
    }
  }
  // The cursor may sit just past the end of the word (the common case
  // when hovering the last character): extend to the word end.
  if end < offset {
    end = offset;
  }
  Some((text[start .. end].to_owned(), start, end))
}

fn is_word_char(ch: char) -> bool {
  ch.is_alphanumeric() || ch == '_'
}

fn floor_char_boundary(text: &str, offset: usize) -> usize {
  let mut offset = offset.min(text.len());
  while offset > 0 && !text.is_char_boundary(offset) {
    offset -= 1;
  }
  offset
}

#[cfg(test)]
mod tests {
  use super::{identifier_at, offset_to_position, position_to_offset};

  #[test]
  fn utf16_columns_count_surrogate_pairs_as_two() {
    // U+1F600 is one char but two UTF-16 code units.
    let text = "a \u{1f600} b\ncd";
    assert_eq!(offset_to_position(text, 6), (0, 4));
    assert_eq!(position_to_offset(text, 0, 4), 6);
    assert_eq!(offset_to_position(text, 7), (0, 5));
    assert_eq!(position_to_offset(text, 1, 1), 10);
    assert_eq!(position_to_offset(text, 9, 9), text.len());
  }

  #[test]
  fn identifier_at_word_middle_end_and_outside() {
    let text = "let total = 1\n";
    assert_eq!(
      identifier_at(text, 5).map(|(word, _, _)| word),
      Some("total".to_owned())
    );
    assert_eq!(
      identifier_at(text, 9).map(|(word, _, _)| word),
      Some("total".to_owned())
    );
    assert_eq!(identifier_at(text, 10), None);
  }
}
