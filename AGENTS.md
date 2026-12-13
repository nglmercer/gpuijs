# Repository guidelines

## Language

Use English by default for commit messages, issues, pull requests, reviews,
comments, documentation, and other project communications. Use another
language when necessary or justified, such as for localization, verbatim
reports, or an audience that needs it.

## Agent attribution

Every issue and pull request must include a short attribution in its body.
State whether the work or submission was automated, agent-assisted, or manual.
Name every agent that contributed and briefly describe its role. If no agent
participated, say so explicitly.

This disclosure is required even when the commits have no `Co-authored-by`
trailer. A commit trailer does not replace the disclosure. Do not invent
agent identities or email addresses.

Example disclosures

- Automated by Codex, which reproduced the issue and filed this report.
- Agent-assisted. Codex implemented the fix and a human reviewed it.
- Manual. No automation or agents were involved.

## Platform support and validation

Windows, Linux, and macOS are the priority desktop targets. Do not merge
platform-specific changes unless the target has been verified by a maintainer
or contributor with access to that platform, or by CI running natively on it.

Architecture-specific targets are in scope only when they can be verified on
real or natively virtualized hardware available to a maintainer, contributor,
or CI runner. Cross-compilation and packaging are not runtime validation. If
no maintainer or contributor can verify an architecture such as ARM64, mark
the corresponding pull request as a draft (or close it when it is not useful)
and track the missing verification access in an issue until validation is
possible.
