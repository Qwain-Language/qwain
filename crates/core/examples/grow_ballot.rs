//! Build both return expressions from holes using only the public editing API.
use qwain_core::{Checks, Expansion, Literal, Logic, Result, Session, DEFAULT_STEPS};

const DRAFT: &str = include_str!("../../../examples/drafts/ballot-roots.qw");

fn fill(session: &mut Session, edit: impl Into<Expansion>) -> Result<()> {
    // This demonstration always addresses the first remaining hole in source order.
    let base = session.revision();
    let id = session.expand(base, 1, edit)?;
    session.accept(base, id)
}

fn main() -> Result<()> {
    let mut session = Session::new(DRAFT)?;
    fill(&mut session, Expansion::bounds("score"))?;
    fill(&mut session, Literal::Int(0))?;
    fill(&mut session, Literal::Int(100))?;

    for (index, parameter) in ["a", "b", "c"].into_iter().enumerate() {
        if index > 0 {
            let base = session.revision();
            let id = session.extend(base, "valid_ballot", Logic::And)?;
            session.accept(base, id)?;
        }
        fill(&mut session, Expansion::call("valid_score"))?;
        fill(&mut session, Expansion::Parameter(parameter.into()))?;

        let Checks::Tested(rows) = session.checks(DEFAULT_STEPS)? else {
            panic!("expected a complete ballot with examples");
        };
        let passed = rows.iter().filter(|row| row.passed()).count();
        println!(
            "revision {}  {passed}/{} examples passed",
            session.revision(),
            rows.len()
        );
        for row in rows.iter().filter(|row| !row.passed()) {
            let args = row.args.iter().map(ToString::to_string).collect::<Vec<_>>();
            println!(
                "  {}({}) expected {} got {}",
                row.function,
                args.join(", "),
                row.expected,
                row.actual
            );
        }
    }

    print!("\n{}", session.source());
    Ok(())
}
