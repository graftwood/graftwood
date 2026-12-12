# Your task

You are writing parts of a Rust, TypeScript, or configuration codebase **from a specification**. Read `SPEC.md` (the requirements) and
the tests it names (black-box tests that must pass and that you must not change). The rest of the project is already here and calls
the missing parts. The files and code regions the spec lists are **missing on purpose**: write them.

## Rules (this is a clean-room exercise, so they matter)

1. **Work only inside this directory.** Do not read, list, or run anything in any other location on this machine, in particular any
   other copy of this project, and run no `git` command (there is no repository here). If you find yourself looking for an existing
   implementation of the missing parts, stop: the spec is all you have. You may read the rest of the project here to see how it uses
   the missing parts.
2. **Write everything in your own words and your own structure:** the code, the documentation comments, the tests, the comments, the
   prose. Names, signatures, derive lists, byte and wire formats, error variants, and the literal strings the spec lists are dictated
   by the spec and are to be used exactly. Anything the spec leaves open (helper names, organization, phrasing) is yours to decide
   freshly. Where there are several natural ways to write something, do not feel bound to the most conventional one; choose the one
   you find clearest.
3. **Tests.** Where the spec asks for unit tests of your own, write them with behavioral names covering the failure paths. The given
   black-box tests are not yours to change.
4. **Quality bar:** the commands the spec lists all pass, and every file you wrote has at least 90% line coverage where the project
   measures it. No `unsafe` (Rust), no blanket lint allows outside test modules.
5. When you finish, **report**: the files you created or changed, every command you ran, any file you read outside this directory (there
   should be none), anything in the spec you found ambiguous and how you resolved it, per-file coverage in one line, and the final
   output of the quality commands.
