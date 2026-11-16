//! TypeScript enum evaluation for the translator.
//!
//! Enums have no runtime object in the generated program: member accesses
//! inline to their JavaScript value (a number or a string). Evaluating the
//! members here keeps the parser walker, the linter, and the C++ emitter on
//! one interpretation of the supported constant subset.

use oxc_ast::ast::*;
use oxc_span::GetSpan;

/// Upper bound for enum numbers. Keeping values inside the JavaScript safe
/// integer range makes every accepted constant exact in `f64`, which is what
/// TypeScript evaluates enum initializers with.
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EnumValue {
    Number(i64),
    String(String),
}

impl EnumValue {
    pub const fn is_number(&self) -> bool {
        matches!(self, Self::Number(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EnumMember {
    pub name: String,
    pub value: EnumValue,
}

/// A supported top-level TypeScript enum.
///
/// Members are values, not a C++ `enum class`: `Color.Red` lowers to the
/// literal so arithmetic and comparisons keep JavaScript semantics.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MxEnum {
    pub name: String,
    pub members: Vec<EnumMember>,
    pub exported: bool,
    /// `const enum` is lowered exactly like a regular enum; the marker is
    /// kept for diagnostics/docs.
    pub is_const: bool,
}

impl MxEnum {
    pub fn member(&self, name: &str) -> Option<&EnumMember> {
        self.members.iter().find(|m| m.name == name)
    }

    /// `true` for string-valued enums. Empty enums have no values and are
    /// treated as numeric for annotation purposes.
    pub fn is_string(&self) -> bool {
        !self.members.is_empty() && self.members.iter().all(|m| !m.value.is_number())
    }

    /// C++ type used for annotations of this enum. Enum values are plain
    /// JavaScript values, so numeric enums map to the integral number type
    /// and string enums to `JsString`.
    pub fn cpp_type(&self) -> &'static str {
        if self.is_string() {
            "JsString"
        } else {
            "int64_t"
        }
    }
}

/// One rejected enum member, positioned at the offending source span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumError {
    pub span: u32,
    pub message: String,
    pub hint: String,
}

/// Evaluate and validate a TypeScript enum declaration.
///
/// Supported members are identifier-named with either a string literal or a
/// numeric constant expression (integer literals, unary `+`/`-`/`~`, prior
/// member references, and arithmetic/bitwise binary operators). Bare numeric
/// members auto-increment from the previous numeric value.
pub fn evaluate_enum(decl: &TSEnumDeclaration<'_>) -> Result<MxEnum, EnumError> {
    if decl.declare {
        return Err(EnumError {
            span: decl.span.start,
            message: format!("ambient `declare enum {}` has no runtime values", decl.id.name),
            hint: "Remove `declare` and give every member a value, or use a plain `const` object"
                .to_string(),
        });
    }

    let mut members: Vec<EnumMember> = Vec::new();
    let mut next_number: i64 = 0;

    for member in &decl.body.members {
        let name = match &member.id {
            TSEnumMemberName::Identifier(id) => id.name.to_string(),
            TSEnumMemberName::String(_) | TSEnumMemberName::ComputedString(_) => {
                return Err(EnumError {
                    span: member.id.span().start,
                    message: "string-named enum members are not supported".to_string(),
                    hint: "Use identifier member names (`Red`) and assign the string value explicitly (`Red = \"red\"`)"
                        .to_string(),
                });
            }
            TSEnumMemberName::ComputedTemplateString(_) => {
                return Err(EnumError {
                    span: member.id.span().start,
                    message: "computed enum member names are not supported".to_string(),
                    hint: "Use identifier member names".to_string(),
                });
            }
        };
        if members.iter().any(|m| m.name == name) {
            return Err(EnumError {
                span: member.id.span().start,
                message: format!("duplicate enum member `{name}`"),
                hint: "Give every member a unique name".to_string(),
            });
        }
        if crate::linter::CPP_KEYWORDS.contains(&name.as_str()) {
            return Err(EnumError {
                span: member.id.span().start,
                message: format!("enum member `{name}` is a C++ keyword"),
                hint: "Rename the member — C++ reserves this word".to_string(),
            });
        }

        let value = if let Some(expr) = &member.initializer {
            eval_constant(expr, &decl.id.name, &members, &name)?
        } else {
            if members.last().is_some_and(|m| !m.value.is_number()) {
                return Err(EnumError {
                    span: member.span.start,
                    message: format!("enum member `{name}` needs an explicit string value"),
                    hint: "Give every member after a string member its own initializer".to_string(),
                });
            }
            let value = next_number;
            if !(-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(&value) {
                return Err(EnumError {
                    span: member.span.start,
                    message: format!(
                        "enum member `{name}` auto-increment left the safe number range"
                    ),
                    hint: "Give the member an explicit value inside ±(2^53 - 1)".to_string(),
                });
            }
            EnumValue::Number(value)
        };

        match &value {
            EnumValue::Number(n) => {
                next_number = n.checked_add(1).ok_or_else(|| EnumError {
                    span: member.span.start,
                    message: format!("enum member `{name}` auto-increment overflows"),
                    hint: "Give the next member an explicit value".to_string(),
                })?;
            }
            EnumValue::String(_) => {}
        }
        members.push(EnumMember { name, value });
    }

    if !members.is_empty()
        && members.iter().any(|m| m.value.is_number())
        && members.iter().any(|m| !m.value.is_number())
    {
        return Err(EnumError {
            span: decl.span.start,
            message: format!("enum `{}` mixes number and string values", decl.id.name),
            hint: "Split it into two enums — one numeric and one string-valued".to_string(),
        });
    }

    Ok(MxEnum { name: decl.id.name.to_string(), members, exported: false, is_const: decl.r#const })
}

fn eval_constant(
    expr: &Expression<'_>,
    enum_name: &str,
    prior: &[EnumMember],
    member_name: &str,
) -> Result<EnumValue, EnumError> {
    match unwrap_ts(expr) {
        Expression::NumericLiteral(lit) => {
            Ok(EnumValue::Number(number_literal(lit.value, lit.span.start, member_name)?))
        }
        Expression::StringLiteral(lit) => Ok(EnumValue::String(lit.value.to_string())),
        Expression::Identifier(id) => {
            let Some(member) = prior.iter().find(|m| m.name == id.name.as_str()) else {
                return Err(EnumError {
                    span: id.span.start,
                    message: format!(
                        "enum member `{member_name}` initializer references `{}`, which is not an earlier member",
                        id.name
                    ),
                    hint: "Initializers may reference earlier members of the same enum".to_string(),
                });
            };
            Ok(member.value.clone())
        }
        Expression::StaticMemberExpression(m)
            if matches!(&m.object, Expression::Identifier(id) if id.name.as_str() == enum_name) =>
        {
            let Some(member) = prior.iter().find(|x| x.name == m.property.name.as_str()) else {
                return Err(EnumError {
                    span: m.span.start,
                    message: format!(
                        "enum member `{member_name}` initializer references `{enum_name}.{}`, which is not an earlier member",
                        m.property.name
                    ),
                    hint: "Initializers may reference earlier members of the same enum".to_string(),
                });
            };
            Ok(member.value.clone())
        }
        Expression::UnaryExpression(u) => {
            let Some(value) = eval_number(&u.argument, enum_name, prior, member_name)? else {
                return Err(EnumError {
                    span: u.span.start,
                    message: format!(
                        "enum member `{member_name}` uses a non-numeric unary initializer"
                    ),
                    hint: "Use `+`, `-`, or `~` on a number or an earlier numeric member"
                        .to_string(),
                });
            };
            let result = match u.operator {
                UnaryOperator::UnaryPlus => value,
                UnaryOperator::UnaryNegation => value.checked_neg().ok_or_else(|| {
                    overflow(u.span.start, member_name)
                })?,
                UnaryOperator::BitwiseNot => i64::from(!(value as i32)),
                _ => {
                    return Err(EnumError {
                        span: u.span.start,
                        message: format!(
                            "enum member `{member_name}` uses unsupported unary operator `{}`",
                            u.operator.as_str()
                        ),
                        hint: "Use `+`, `-`, or `~` on a number or an earlier numeric member".to_string(),
                    });
                }
            };
            check_safe(result, u.span.start, member_name)?;
            Ok(EnumValue::Number(result))
        }
        Expression::BinaryExpression(b) => {
            let left = eval_number(&b.left, enum_name, prior, member_name)?;
            let right = eval_number(&b.right, enum_name, prior, member_name)?;
            let (Some(left), Some(right)) = (left, right) else {
                return Err(EnumError {
                    span: b.span.start,
                    message: format!(
                        "enum member `{member_name}` uses unsupported binary operator `{}`",
                        b.operator.as_str()
                    ),
                    hint: "Numeric enum initializers support arithmetic, bitwise, and shift operators on numbers and earlier numeric members".to_string(),
                });
            };
            let result = binary(b.operator, left, right, b.span.start, member_name)?;
            check_safe(result, b.span.start, member_name)?;
            Ok(EnumValue::Number(result))
        }
        other => Err(EnumError {
            span: other.span().start,
            message: format!(
                "enum member `{member_name}` has a computed initializer that cannot be evaluated at build time"
            ),
            hint: "Use a number, a string literal, an earlier member, or arithmetic on those values"
                .to_string(),
        }),
    }
}

/// Evaluate a numeric constant expression, or return `None` when the
/// expression is a value of another type (string literal/string member).
fn eval_number(
    expr: &Expression<'_>,
    enum_name: &str,
    prior: &[EnumMember],
    member_name: &str,
) -> Result<Option<i64>, EnumError> {
    match eval_constant(expr, enum_name, prior, member_name)? {
        EnumValue::Number(n) => Ok(Some(n)),
        EnumValue::String(_) => Ok(None),
    }
}

fn binary(
    op: BinaryOperator,
    left: i64,
    right: i64,
    span: u32,
    member_name: &str,
) -> Result<i64, EnumError> {
    let checked = |value: Option<i64>| value.ok_or_else(|| overflow(span, member_name));
    match op {
        BinaryOperator::Addition => checked(left.checked_add(right)),
        BinaryOperator::Subtraction => checked(left.checked_sub(right)),
        BinaryOperator::Multiplication => checked(left.checked_mul(right)),
        BinaryOperator::Division => {
            if right == 0 {
                return Err(EnumError {
                    span,
                    message: format!("enum member `{member_name}` divides by zero"),
                    hint: "Give the division a non-zero divisor".to_string(),
                });
            }
            if left % right != 0 {
                return Err(EnumError {
                    span,
                    message: format!(
                        "enum member `{member_name}` division produces a fractional value"
                    ),
                    hint: "Enum values must be whole numbers".to_string(),
                });
            }
            checked(left.checked_div(right))
        }
        BinaryOperator::Remainder => {
            if right == 0 {
                return Err(EnumError {
                    span,
                    message: format!("enum member `{member_name}` takes a remainder by zero"),
                    hint: "Give the remainder a non-zero divisor".to_string(),
                });
            }
            checked(left.checked_rem(right))
        }
        BinaryOperator::Exponential => {
            if right < 0 {
                return Err(EnumError {
                    span,
                    message: format!(
                        "enum member `{member_name}` uses a negative exponent (fractional result)"
                    ),
                    hint: "Enum values must be whole numbers".to_string(),
                });
            }
            let exponent = u32::try_from(right).map_err(|_| overflow(span, member_name))?;
            checked(left.checked_pow(exponent))
        }
        BinaryOperator::ShiftLeft => Ok(i64::from((left as i32).wrapping_shl((right as u32) & 31))),
        BinaryOperator::ShiftRight => {
            Ok(i64::from((left as i32).wrapping_shr((right as u32) & 31)))
        }
        BinaryOperator::ShiftRightZeroFill => Ok(i64::from((left as u32) >> ((right as u32) & 31))),
        BinaryOperator::BitwiseOR => Ok(i64::from((left as i32) | (right as i32))),
        BinaryOperator::BitwiseXOR => Ok(i64::from((left as i32) ^ (right as i32))),
        BinaryOperator::BitwiseAnd => Ok(i64::from((left as i32) & (right as i32))),
        _ => Err(EnumError {
            span,
            message: format!(
                "enum member `{member_name}` uses unsupported binary operator `{}`",
                op.as_str()
            ),
            hint: "Numeric enum initializers support arithmetic, bitwise, and shift operators"
                .to_string(),
        }),
    }
}

fn number_literal(value: f64, span: u32, member_name: &str) -> Result<i64, EnumError> {
    if !value.is_finite() || value.fract() != 0.0 {
        return Err(EnumError {
            span,
            message: format!("enum member `{member_name}` is not a whole number"),
            hint: "Enum values must be whole numbers".to_string(),
        });
    }
    if !(-9_007_199_254_740_992.0..9_007_199_254_740_992.0).contains(&value) {
        return Err(EnumError {
            span,
            message: format!("enum member `{member_name}` is outside the safe number range"),
            hint: "Use a value inside ±(2^53 - 1)".to_string(),
        });
    }
    Ok(value as i64)
}

fn check_safe(value: i64, span: u32, member_name: &str) -> Result<(), EnumError> {
    if !(-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(&value) {
        return Err(overflow(span, member_name));
    }
    Ok(())
}

fn overflow(span: u32, member_name: &str) -> EnumError {
    EnumError {
        span,
        message: format!("enum member `{member_name}` overflows the safe number range"),
        hint: "Use a smaller value inside ±(2^53 - 1)".to_string(),
    }
}

fn unwrap_ts<'a, 'b>(expr: &'b Expression<'a>) -> &'b Expression<'a> {
    match expr {
        Expression::ParenthesizedExpression(p) => unwrap_ts(&p.expression),
        Expression::TSAsExpression(e) => unwrap_ts(&e.expression),
        Expression::TSSatisfiesExpression(e) => unwrap_ts(&e.expression),
        Expression::TSNonNullExpression(e) => unwrap_ts(&e.expression),
        Expression::TSTypeAssertion(e) => unwrap_ts(&e.expression),
        _ => expr,
    }
}
