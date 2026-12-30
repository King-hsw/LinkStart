use crate::model::{Action, IconSource, SearchItem};
use crate::provider::CommandProvider;

/// 内置实时计算器 Provider（零外部依赖，支持四则运算、括号、小数、一元正负号与百分号）。
pub struct CalculatorProvider;

impl CommandProvider for CalculatorProvider {
    fn id(&self) -> &str {
        "builtin.calculator"
    }

    fn dynamic_query(&self, query: &str) -> Vec<SearchItem> {
        let trimmed = query.trim();
        // 至少包含一个运算符或括号，避免纯数字输入（如应用名 "1Password" 的 "1"）误触发计算器
        if !trimmed
            .chars()
            .any(|c| matches!(c, '+' | '-' | '*' | '/' | '(' | ')' | '%'))
        {
            return Vec::new();
        }

        let Some(value) = evaluate_expression(trimmed) else {
            return Vec::new();
        };

        let formatted = format_number(value);
        vec![
            SearchItem::new(
                format!("calc:{trimmed}"),
                formatted.clone(),
                Action::CopyToClipboard(formatted.clone()),
            )
            .with_subtitle(format!("{trimmed} = {formatted} · 回车复制结果"))
            .with_icon(IconSource::Builtin("calculator".to_string()))
            .with_score(2_200),
        ]
    }
}

pub fn evaluate_expression(input: &str) -> Option<f64> {
    let tokens = tokenize(input)?;
    if tokens.is_empty() {
        return None;
    }
    let mut parser = Parser { tokens, pos: 0 };
    let val = parser.parse_expr()?;
    if parser.pos != parser.tokens.len() || !val.is_finite() {
        return None;
    }
    Some(val)
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    LParen,
    RParen,
}

fn tokenize(input: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch.is_ascii_digit() || ch == '.' {
            let start = i;
            let mut dot_seen = ch == '.';
            i += 1;
            while i < chars.len() {
                let c = chars[i];
                if c.is_ascii_digit() {
                    i += 1;
                } else if c == '.' && !dot_seen {
                    dot_seen = true;
                    i += 1;
                } else {
                    break;
                }
            }
            let num_str: String = chars[start..i].iter().collect();
            let num: f64 = num_str.parse().ok()?;
            tokens.push(Token::Number(num));
            continue;
        }

        match ch {
            '+' => tokens.push(Token::Plus),
            '-' => tokens.push(Token::Minus),
            '*' | '×' => tokens.push(Token::Star),
            '/' | '÷' => tokens.push(Token::Slash),
            '%' => tokens.push(Token::Percent),
            '(' | '（' => tokens.push(Token::LParen),
            ')' | '）' => tokens.push(Token::RParen),
            _ => return None,
        }
        i += 1;
    }

    Some(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let tok = self.tokens.get(self.pos).cloned();
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    fn parse_expr(&mut self) -> Option<f64> {
        let mut lhs = self.parse_term()?;
        while let Some(tok) = self.peek() {
            match tok {
                Token::Plus => {
                    self.next();
                    lhs += self.parse_term()?;
                }
                Token::Minus => {
                    self.next();
                    lhs -= self.parse_term()?;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_term(&mut self) -> Option<f64> {
        let mut lhs = self.parse_unary()?;
        while let Some(tok) = self.peek() {
            match tok {
                Token::Star => {
                    self.next();
                    lhs *= self.parse_unary()?;
                }
                Token::Slash => {
                    self.next();
                    let rhs = self.parse_unary()?;
                    if rhs.abs() < f64::EPSILON {
                        return None;
                    }
                    lhs /= rhs;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_unary(&mut self) -> Option<f64> {
        match self.peek() {
            Some(Token::Plus) => {
                self.next();
                self.parse_unary()
            }
            Some(Token::Minus) => {
                self.next();
                Some(-self.parse_unary()?)
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Option<f64> {
        let mut val = self.parse_primary()?;
        while matches!(self.peek(), Some(Token::Percent)) {
            self.next();
            val /= 100.0;
        }
        Some(val)
    }

    fn parse_primary(&mut self) -> Option<f64> {
        match self.next()? {
            Token::Number(n) => Some(n),
            Token::LParen => {
                let inner = self.parse_expr()?;
                match self.next() {
                    Some(Token::RParen) => Some(inner),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

fn format_number(val: f64) -> String {
    if (val - val.round()).abs() < 1e-10 && val.abs() < 1e15 {
        format!("{}", val.round() as i64)
    } else {
        let s = format!("{val:.8}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_arithmetic_and_parentheses() {
        assert_eq!(evaluate_expression("128 * 3.5 + 24"), Some(472.0));
        assert_eq!(evaluate_expression("(100 - 15) / 5"), Some(17.0));
        assert_eq!(evaluate_expression("-5 + 20% * 50"), Some(5.0));
        assert_eq!(evaluate_expression("10 / 0"), None);
    }

    #[test]
    fn ignores_plain_numbers_and_non_math_queries() {
        let provider = CalculatorProvider;
        assert!(provider.dynamic_query("1").is_empty());
        assert!(provider.dynamic_query("wechat").is_empty());

        let hits = provider.dynamic_query("2 + 3 * 4");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "14");
        assert_eq!(hits[0].action, Action::CopyToClipboard("14".to_string()));
    }
}
