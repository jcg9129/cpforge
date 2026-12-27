//! Shared query compiler and evaluator. Field tables belong to each item kind.
pub mod fuzzy;
use fuzzy::{Candidate, Pattern};
use std::collections::BTreeMap;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub column: usize,
    pub message: String,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "query:{}: {}", self.column, self.message)
    }
}
impl std::error::Error for Error {}
impl From<Error> for crate::error::Error {
    fn from(error: Error) -> Self {
        Self::Query(error.to_string())
    }
}
fn error(column: usize, message: impl Into<String>) -> Error {
    Error {
        column,
        message: message.into(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Exact,
    Tag,
    Fuzzy,
    Date,
    Status,
}
#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub name: &'static str,
    pub kind: FieldKind,
}
pub const PROBLEM_FIELDS: &[Field] = &[
    Field {
        name: "tag",
        kind: FieldKind::Tag,
    },
    Field {
        name: "status",
        kind: FieldKind::Status,
    },
    Field {
        name: "site",
        kind: FieldKind::Exact,
    },
    Field {
        name: "contest",
        kind: FieldKind::Exact,
    },
    Field {
        name: "name",
        kind: FieldKind::Exact,
    },
    Field {
        name: "title",
        kind: FieldKind::Fuzzy,
    },
    Field {
        name: "solved",
        kind: FieldKind::Date,
    },
    Field {
        name: "created",
        kind: FieldKind::Date,
    },
    Field {
        name: "updated",
        kind: FieldKind::Date,
    },
    Field {
        name: "archived",
        kind: FieldKind::Date,
    },
];

/// Fields for public contest indexes. Dates share problem local-day semantics.
pub const CONTEST_FIELDS: &[Field] = &[
    Field {
        name: "phase",
        kind: FieldKind::Exact,
    },
    Field {
        name: "start",
        kind: FieldKind::Date,
    },
    Field {
        name: "title",
        kind: FieldKind::Fuzzy,
    },
    Field {
        name: "kind",
        kind: FieldKind::Exact,
    },
];

/// An owned, reusable searchable view, independent of TOML and command/UI types.
#[derive(Clone, Debug, Default)]
pub struct Item {
    text: Candidate,
    values: BTreeMap<String, Vec<String>>,
    fuzzy: BTreeMap<String, Candidate>,
}
impl Item {
    pub fn new(text: &str) -> Self {
        Self {
            text: Candidate::new(text),
            ..Self::default()
        }
    }
    pub fn set(&mut self, field: &str, values: impl IntoIterator<Item = String>) {
        self.values
            .insert(field.into(), values.into_iter().collect());
    }
    pub fn title(&mut self, title: &str) {
        self.fuzzy.insert("title".into(), Candidate::new(title));
    }
}

#[derive(Clone, Debug)]
enum Expr {
    Word(Pattern),
    Field(Field, Vec<(String, Pattern)>),
    Not(Box<Expr>),
    And(Vec<Expr>),
    Or(Vec<Expr>),
}
#[derive(Clone, Debug)]
pub struct Query {
    root: Expr,
    pub has_words: bool,
    pub has_dates: bool,
}
impl Query {
    pub fn parse(text: &str, fields: &[Field]) -> Result<Self, Error> {
        let tokens = lex(text)?;
        let mut parser = Parser {
            tokens,
            at: 0,
            end: text.chars().count() + 1,
            fields,
            has_words: false,
            has_dates: false,
            depth: 0,
        };
        let root = if parser.tokens.is_empty() {
            Expr::And(Vec::new())
        } else {
            parser.or()?
        };
        if let Some(token) = parser.peek() {
            return Err(error(token.column, "unbalanced parenthesis"));
        }
        Ok(Self {
            root,
            has_words: parser.has_words,
            has_dates: parser.has_dates,
        })
    }
    pub fn problems(text: &str) -> Result<Self, Error> {
        Self::parse(text, PROBLEM_FIELDS)
    }
    pub fn uses_field(&self, name: &str) -> bool {
        fn contains(expr: &Expr, name: &str) -> bool {
            match expr {
                Expr::Field(field, _) => field.name == name,
                Expr::Not(expr) => contains(expr, name),
                Expr::And(xs) | Expr::Or(xs) => xs.iter().any(|expr| contains(expr, name)),
                Expr::Word(_) => false,
            }
        }
        contains(&self.root, name)
    }
    pub fn score(&self, item: &Item, zone: &jiff::tz::TimeZone) -> Option<i64> {
        evaluate(&self.root, item, zone)
    }
    /// Contest headings can match plain-word queries without inventing fields.
    pub fn plain_score(&self, text: &str) -> Option<i64> {
        fn plain(expr: &Expr) -> bool {
            match expr {
                Expr::Field(..) => false,
                Expr::Not(expr) => plain(expr),
                Expr::And(xs) | Expr::Or(xs) => xs.iter().all(plain),
                Expr::Word(_) => true,
            }
        }
        if self.has_words && plain(&self.root) {
            self.score(&Item::new(text), &jiff::tz::TimeZone::UTC)
        } else {
            None
        }
    }
}
fn evaluate(expr: &Expr, item: &Item, zone: &jiff::tz::TimeZone) -> Option<i64> {
    match expr {
        Expr::Word(pattern) => pattern.score(&item.text),
        Expr::Field(field, alternatives) => alternatives
            .iter()
            .filter_map(|(value, pattern)| match field.kind {
                FieldKind::Fuzzy => item
                    .fuzzy
                    .get(field.name)
                    .and_then(|text| pattern.score(text)),
                FieldKind::Tag => item
                    .values
                    .get(field.name)
                    .is_some_and(|values| {
                        values
                            .iter()
                            .any(|actual| actual.eq_ignore_ascii_case(value))
                    })
                    .then_some(0),
                FieldKind::Exact | FieldKind::Status => item
                    .values
                    .get(field.name)
                    .is_some_and(|values| values.contains(value))
                    .then_some(0),
                FieldKind::Date => item
                    .values
                    .get(field.name)
                    .is_some_and(|values| {
                        values
                            .iter()
                            .any(|text| crate::organisation_dates::matches_value(text, value, zone))
                    })
                    .then_some(0),
            })
            .max(),
        Expr::Not(expr) => evaluate(expr, item, zone).is_none().then_some(0),
        Expr::And(xs) => xs
            .iter()
            .try_fold(0, |sum, x| evaluate(x, item, zone).map(|score| sum + score)),
        Expr::Or(xs) => xs.iter().filter_map(|x| evaluate(x, item, zone)).max(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Bare(String),
    Quoted(String),
    Or,
    Minus,
    Open,
    Close,
    Comma,
}
#[derive(Clone, Debug)]
struct Token {
    kind: Kind,
    column: usize,
    end: usize,
}
fn lex(text: &str) -> Result<Vec<Token>, Error> {
    let mut chars = text.chars().enumerate().peekable();
    let mut tokens = Vec::new();
    while let Some((index, ch)) = chars.next() {
        if ch.is_whitespace() {
            continue;
        }
        let column = index + 1;
        let mut end = column + 1;
        let kind = match ch {
            '(' => Kind::Open,
            ')' => Kind::Close,
            '|' => Kind::Or,
            '-' => Kind::Minus,
            ',' => Kind::Comma,
            '"' => {
                let mut value = String::new();
                let mut closed = false;
                while let Some((index, ch)) = chars.next() {
                    end = index + 2;
                    match ch {
                        '"' => {
                            closed = true;
                            break;
                        }
                        '\\' => match chars.next() {
                            Some((index, escaped @ ('"' | '\\'))) => {
                                value.push(escaped);
                                end = index + 2;
                            }
                            Some((index, _)) => {
                                return Err(error(index + 1, "invalid quote escape"));
                            }
                            None => break,
                        },
                        _ => value.push(ch),
                    }
                }
                if !closed {
                    return Err(error(column, "unterminated quote"));
                }
                Kind::Quoted(value)
            }
            _ => {
                let mut value = String::from(ch);
                while let Some(&(index, ch)) = chars.peek() {
                    if ch.is_whitespace() || matches!(ch, '(' | ')' | '|' | ',' | '"') {
                        break;
                    }
                    chars.next();
                    value.push(ch);
                    end = index + 2;
                }
                if value == "OR" {
                    Kind::Or
                } else {
                    Kind::Bare(value)
                }
            }
        };
        tokens.push(Token { kind, column, end });
    }
    Ok(tokens)
}
struct Parser<'a> {
    depth: usize,
    tokens: Vec<Token>,
    at: usize,
    end: usize,
    fields: &'a [Field],
    has_words: bool,
    has_dates: bool,
}
impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }
    fn column(&self) -> usize {
        self.peek().map_or(self.end, |token| token.column)
    }
    fn or(&mut self) -> Result<Expr, Error> {
        let mut xs = vec![self.and()?];
        while self.peek().is_some_and(|t| t.kind == Kind::Or) {
            let column = self.column();
            self.at += 1;
            if self
                .peek()
                .is_none_or(|t| matches!(t.kind, Kind::Or | Kind::Close))
            {
                return Err(error(column, "stray or trailing OR"));
            }
            xs.push(self.and()?);
        }
        Ok(Expr::Or(xs))
    }
    fn and(&mut self) -> Result<Expr, Error> {
        let mut xs = vec![self.unary()?];
        while self
            .peek()
            .is_some_and(|t| !matches!(t.kind, Kind::Or | Kind::Close))
        {
            xs.push(self.unary()?);
        }
        Ok(Expr::And(xs))
    }
    fn unary(&mut self) -> Result<Expr, Error> {
        if self.depth >= 128 {
            return Err(error(self.column(), "query nesting is too deep"));
        }
        self.depth += 1;
        let result = self.unary_inner();
        self.depth -= 1;
        result
    }
    fn unary_inner(&mut self) -> Result<Expr, Error> {
        if self.peek().is_some_and(|t| t.kind == Kind::Minus) {
            let column = self.column();
            self.at += 1;
            if self
                .peek()
                .is_none_or(|t| matches!(t.kind, Kind::Or | Kind::Close | Kind::Comma))
            {
                return Err(error(column, "- needs an operand"));
            }
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        self.atom()
    }
    fn atom(&mut self) -> Result<Expr, Error> {
        let token = self
            .peek()
            .cloned()
            .ok_or_else(|| error(self.end, "expected an operand"))?;
        self.at += 1;
        match token.kind {
            Kind::Open => {
                if self.peek().is_none_or(|t| t.kind == Kind::Close) {
                    return Err(error(token.column, "unbalanced parenthesis"));
                }
                let expr = self.or()?;
                if self.peek().is_none_or(|t| t.kind != Kind::Close) {
                    return Err(error(token.column, "unbalanced parenthesis"));
                }
                self.at += 1;
                Ok(expr)
            }
            Kind::Close => Err(error(token.column, "unbalanced parenthesis")),
            Kind::Or => Err(error(token.column, "stray or trailing OR")),
            Kind::Comma => Err(error(token.column, "empty value")),
            Kind::Minus => unreachable!(),
            Kind::Bare(ref text) if text.contains(':') => {
                let (name, first) = text.split_once(':').expect("colon");
                let field = *self
                    .fields
                    .iter()
                    .find(|field| field.name == name)
                    .ok_or_else(|| error(token.column, format!("unknown field: {name}")))?;
                let column = token.column + name.chars().count() + 1;
                let mut values = Vec::new();
                if first.is_empty() {
                    if self.peek().is_none_or(|next| next.column != token.end) {
                        return Err(error(column, "empty value"));
                    }
                    values.push(self.value(field)?);
                } else {
                    values.push(self.checked_value(field, first.to_owned(), column)?);
                }
                while self.peek().is_some_and(|t| t.kind == Kind::Comma) {
                    self.at += 1;
                    values.push(self.value(field)?);
                }
                self.has_words |= field.kind == FieldKind::Fuzzy;
                self.has_dates |= field.kind == FieldKind::Date;
                Ok(Expr::Field(field, values))
            }
            Kind::Bare(text) | Kind::Quoted(text) => {
                if text.is_empty() {
                    return Err(error(token.column, "empty value"));
                }
                self.has_words = true;
                Ok(Expr::Word(Pattern::new(&text)))
            }
        }
    }
    fn value(&mut self, field: Field) -> Result<(String, Pattern), Error> {
        let token = self
            .peek()
            .cloned()
            .ok_or_else(|| error(self.end, "empty value"))?;
        match token.kind {
            Kind::Bare(text) | Kind::Quoted(text) => {
                self.at += 1;
                self.checked_value(field, text, token.column)
            }
            _ => Err(error(token.column, "empty value")),
        }
    }
    fn checked_value(
        &self,
        field: Field,
        text: String,
        column: usize,
    ) -> Result<(String, Pattern), Error> {
        if text.is_empty() {
            return Err(error(column, "empty value"));
        }
        if field.kind == FieldKind::Date {
            crate::cli::date_range(&text)
                .map_err(|message| error(column, format!("invalid date range: {message}")))?;
        }
        if (field.name == "phase" && !["upcoming", "running", "ended"].contains(&text.as_str()))
            || (field.name == "kind" && !["contest", "gym"].contains(&text.as_str()))
        {
            return Err(error(column, format!("unknown {}: {text}", field.name)));
        }
        if field.kind == FieldKind::Status {
            crate::cli::status_name(&text)
                .map_err(|_| error(column, format!("unknown status: {text}")))?;
        }
        let pattern = Pattern::new(&text);
        Ok((
            if field.kind == FieldKind::Tag {
                text.to_ascii_lowercase()
            } else {
                text
            },
            pattern,
        ))
    }
}

pub(crate) fn problem_item(
    problem: &crate::organisation_read::Problem,
    contests: &[crate::organisation_read::Contest],
) -> Item {
    let identity = problem.selected.identity.to_string();
    let name = problem.selected.identity.name().to_string();
    let fields = problem.fields();
    let title = fields
        .and_then(|f| f.get("title"))
        .and_then(toml_edit::Item::as_str)
        .unwrap_or("");
    let tags = crate::organisation::tags(fields.and_then(|f| f.get("tags"))).unwrap_or_default();
    let mut item = Item::new(&format!("{name} {identity} {title} {}", tags.join(" ")));
    let native = identity
        .split_once(':')
        .map_or(identity.as_str(), |(_, native)| native)
        .to_owned();
    item.set("name", [name, identity.clone(), native]);
    item.set("tag", tags);
    item.set("status", problem.status().map(str::to_owned));
    item.set(
        "site",
        [identity.split(':').next().unwrap_or("local").to_owned()],
    );
    item.set(
        "contest",
        contests
            .iter()
            .filter(|c| c.members().contains(&identity.as_str()))
            .map(|contest| contest.name.clone()),
    );
    item.title(title);
    for (field, stored) in [
        ("created", "created_at"),
        ("updated", "updated_at"),
        ("solved", "solved_at"),
        ("archived", "archived_at"),
    ] {
        item.set(
            field,
            fields
                .and_then(|f| f.get(stored))
                .and_then(toml_edit::Item::as_str)
                .map(str::to_owned),
        );
    }
    item
}
pub(crate) fn problem_score(
    filters: &crate::cli::Filters,
    problem: &crate::organisation_read::Problem,
    contests: &[crate::organisation_read::Contest],
    zone: &jiff::tz::TimeZone,
) -> Option<i64> {
    filters.parsed_query.as_ref().map_or(Some(0), |query| {
        let mut item = problem_item(problem, contests);
        if !filters.query_archived {
            item.values.remove("archived");
        }
        query.score(&item, zone)
    })
}

#[cfg(test)]
mod tests;
