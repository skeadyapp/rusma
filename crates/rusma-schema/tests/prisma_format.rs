//! Golden test against `prisma format` 7.10.1.
//!
//! `basic.expected.prisma` was produced by running `prisma format` on the
//! unformatted `basic.prisma` fixture.

#[test]
fn matches_prisma_format_output() {
    let input = include_str!("../../../tests/fixtures/formatter/basic.prisma");
    let expected = include_str!("../../../tests/fixtures/formatter/basic.expected.prisma");
    let schema = rusma_schema::parse(input).expect("fixture parses");
    let formatted = rusma_schema::format(&schema);
    assert_eq!(formatted, expected);
}

#[test]
fn formatting_is_idempotent() {
    let input = include_str!("../../../tests/fixtures/formatter/basic.prisma");
    let schema = rusma_schema::parse(input).expect("fixture parses");
    let once = rusma_schema::format(&schema);
    let reparsed = rusma_schema::parse(&once).expect("formatted fixture parses");
    let twice = rusma_schema::format(&reparsed);
    assert_eq!(once, twice);
}
