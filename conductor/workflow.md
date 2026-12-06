# Project Workflow

## Guiding Principles

1.  **The Plan is the Source of Truth:** All work must be tracked in `plan.md`
2.  **The Tech Stack is Deliberate:** Changes to the tech stack must be
    documented in `tech-stack.md` *before* implementation
3.  **Test-Driven Development:** Write unit tests before implementing
    functionality
4.  **High Code Coverage:** Aim for >80% code coverage for all modules
5.  **User Experience First:** Every decision should prioritize user experience
6.  **Non-Interactive & CI-Aware:** Prefer non-interactive commands. Use
    `CI=true` for watch-mode tools (tests, linters) to ensure single execution.

## Task Workflow

All tasks follow a strict lifecycle:

### Standard Task Workflow

1.  **Select Task:** Choose the next available task from `plan.md` in sequential
    order

2.  **Mark In Progress:** Before beginning work, edit `plan.md` and change the
    task from `[ ]` to `[~]`

3.  **Write Failing Tests (Red Phase):**

    -   Create a new test file for the feature or bug fix.
    -   Write one or more unit tests that clearly define the expected behavior
        and acceptance criteria for the task.
    -   **CRITICAL:** Run the tests and confirm that they fail as expected. This
        is the "Red" phase of TDD. Do not proceed until you have failing tests.

4.  **Implement to Pass Tests (Green Phase):**

    -   Write the minimum amount of application code necessary to make the
        failing tests pass.
    -   Run the test suite again and confirm that all tests now pass. This is
        the "Green" phase.

5.  **Refactor (Optional but Recommended):**

    -   With the safety of passing tests, refactor the implementation code and
        the test code to improve clarity, remove duplication, and enhance
        performance without changing the external behavior.
    -   Rerun tests to ensure they still pass after refactoring.

6.  **Verify Coverage:** Run coverage reports using the project's chosen tools.
    Target: >80% coverage for new code.

7.  **Document Deviations:** If implementation differs from tech stack:

    -   **STOP** implementation
    -   Update `tech-stack.md` with new design
    -   Add dated note explaining the change
    -   Resume implementation

8.  **Commit Code Changes:**

    -   Stage all code changes related to the task.
    -   Propose a clear, concise commit message e.g, `feat(render): Add terrain mesh`.
    -   Perform the commit.

9.  **Attach Task Summary with Git Notes:**

    -   **Step 9.1: Get Commit Hash:** Obtain the hash of the *just-completed
        commit* (`git log -1 --format="%H"`).
    -   **Step 9.2: Draft Note Content:** Create a detailed summary for the
        completed task. This should include the task name, a summary of changes,
        a list of all created/modified files, and the core "why" for the change.
    -   **Step 9.3: Attach Note:** Use the `git notes` command to attach the
        summary to the commit:
        `git notes add -m "<note content>" <commit_hash>`

10. **Get and Record Task Commit SHA:**

    -   **Step 10.1: Update Plan:** Read `plan.md`, find the line for the
        completed task, update its status from `[~]` to `[x]`, and append the
        first 7 characters of the *just-completed commit's* commit hash.
    -   **Step 10.2: Write Plan:** Write the updated content back to `plan.md`.

11. **Commit Plan Update:**

    -   **Action:** Stage the modified `plan.md` file.
    -   **Action:** Commit this change with a descriptive message (e.g.,
        `conductor(plan): Mark task 'Create user model' as complete`).

### Task Correction & Plan Amendment Workflows

When an implemented task or phase requires corrections, amendments, or additions, follow these standard workflows to maintain plan integrity and avoid untracked code drift:

1.  **In-Flight Refinements:** If minor gaps are found while a task is actively
    in-progress (`[~]`), make the adjustments directly in the active
    implementation stream and ensure passing tests before committing.
2.  **Code Review Corrections (`conductor-review`):** If issues are identified
    during or after a code review, instruct the agent to review your changes
    (e.g., *"run a review"* or triggering the action manually in compatible
    clients). The review agent will automatically append a `Review Fixes` phase
    to `plan.md` so that correction tasks are formally tracked and
    checkpointed.
3.  **Logical State Reversions (`conductor-revert`):** If a task implementation
    is fundamentally flawed or needs to be redone, instruct the agent to revert
    the changes (e.g., *"revert the last task"* or triggering the action
    manually in compatible clients). This safely rolls back associated git
    commits and resets the task state in `plan.md` back to pending `[ ]` to
    allow a clean restart.

### Phase Completion Verification and Checkpointing Protocol

**Trigger:** This protocol is executed immediately after a task is completed
that also concludes a phase in `plan.md`.

1.  **Announce Protocol Start:** Inform the user that the phase is complete and
    the verification and checkpointing protocol has begun.

2.  **Ensure Test Coverage for Phase Changes:**

    -   **Step 2.1: Determine Phase Scope:** To identify the files changed in
        this phase, you must first find the starting point. Read `plan.md` to
        find the Git commit SHA of the *previous* phase's checkpoint. If no
        previous checkpoint exists, the scope is all changes since the first
        commit.
    -   **Step 2.2: List Changed Files:** Execute `git diff --name-only
        <previous_checkpoint_sha> HEAD` to get a precise list of all files
        modified during this phase.
    -   **Step 2.3: Verify and Create Tests:** For each file in the list:
        -   **CRITICAL:** First, check its extension. Exclude non-code files
            (e.g., `.json`, `.md`, `.yaml`).
        -   For each remaining code file, verify a corresponding test file
            or inline `#[cfg(test)]` module exists.
        -   If tests are missing, you **must** create them following the
            workspace's Rust test conventions (`#[cfg(test)]` / `tests/`).

3.  **Execute Automated Tests with Proactive Debugging:**

    -   Before execution, you **must** announce the exact shell command you will
        use to run the tests.
    -   **Example Announcement:** "I will now run the automated test suite to
        verify the phase. **Command:** `. .\activate.ps1; cargo test --workspace`"
    -   Execute the announced command.
    -   If tests fail, you **must** inform the user and begin debugging. You may
        attempt to propose a fix a **maximum of two times**. If the tests still
        fail after your second proposed fix, you **must stop**, report the
        persistent failure, and ask the user for guidance.

4.  **Propose a Detailed, Actionable Manual Verification Plan:**

    -   **CRITICAL:** To generate the plan, first analyze `product.md`,
        `product-guidelines.md`, and `plan.md` to determine the user-facing
        goals of the completed phase.
    -   You **must** generate a step-by-step plan that walks the user through
        the verification process, including any necessary commands and specific,
        expected outcomes.

5.  **Await Explicit User Feedback:**

    -   After presenting the detailed plan, ask the user for confirmation:
        "**Does this meet your expectations? Please confirm with yes or provide
        feedback on what needs to be changed.**"
    -   **PAUSE** and await the user's response. Do not proceed without an
        explicit yes or confirmation.

6.  **Identify Target Commit for Report:**

    -   Do NOT create a new empty commit for checkpointing.
    -   Identify the hash of the last functional commit made during this phase. This will be the target for the verification report.

7.  **Attach Auditable Verification Report using Git Notes:**

    -   **Step 7.1: Draft Note Content:** Create a detailed verification report
        including the automated test command, the manual verification steps, and
        the user's confirmation.
    -   **Step 7.2: Attach Note:** Use the `git notes` command to attach the full report to the target commit identified in step 6.

8.  **Get and Record Phase Checkpoint SHA:**

    -   **Step 8.1: Get Commit Hash:** Obtain the hash of the *just-created
        checkpoint commit* (`git log -1 --format="%H"`).
    -   **Step 8.2: Update Plan:** Read `plan.md`, find the heading for the
        completed phase, and append the first 7 characters of the commit hash in
        the format `[checkpoint: <sha>]`.
    -   **Step 8.3: Write Plan:** Write the updated content back to `plan.md`.

9.  **Commit Plan Update:**

    -   **Action:** Stage the modified `plan.md` file.
    -   **Action:** Commit this change with a descriptive message following the
        format `conductor(plan): Mark phase '<PHASE NAME>' as complete`.

10. **Announce Completion:** Inform the user that the phase is complete and the
    checkpoint has been created, with the detailed verification report attached
    as a git note.

### Quality Gates

Before marking any task complete, verify:

-   [ ] All tests pass (`cargo test --workspace`)
-   [ ] Code coverage meets requirements (>80%)
-   [ ] Code follows project's code style guidelines (`conductor/code_styleguides/general.md`, `rustfmt.toml`, `AGENTS.md`)
-   [ ] All public functions/methods/structs have Rust doc comments (`///`)
-   [ ] Strict Rust type safety and `unsafe_code = "deny"` enforced
-   [ ] Zero formatting or lint errors (`cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets -- -D warnings`)
-   [ ] Release binary and performance budgets respected (`< 30 MB`, `--self-test < 1 s`, `--check-budget < 3 s`)
-   [ ] Documentation and PT-BR `strings.rs` updated if needed
-   [ ] No security vulnerabilities or non-compliant tiles/licenses introduced

## Development Commands

### Setup

```powershell
# Ativar o ambiente virtual isolado (.venv\cargo, MSVC Build Tools e Windows SDK)
. .\activate.ps1

# Apenas quando novas dependências forem adicionadas ao Cargo.toml
cargo fetch
```

### Daily Development

```powershell
. .\activate.ps1
cargo run -p rm_app
cargo test --workspace
cargo bench --workspace --no-run
```

### Before Committing

```powershell
. .\activate.ps1
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --locked
powershell -ExecutionPolicy Bypass -File .\scripts\verify-release-budget.ps1 -SkipBuild
```

## Testing Requirements

### Unit Testing

-   Every crate/module must have corresponding unit tests (`#[cfg(test)]`).
-   Use headless `egui::Context` tests for UI components (always calling `out.textures_delta.clear()`).
-   Mock or serve local fixtures for network/OGC/geocoding tests.
-   Test both success and failure cases (invalid geometries, missing `.prj`, offline fallback).

### Integration Testing

-   Test complete import/export roundtrips (`SHP`, `KML`/`KMZ`, `GPKG`, `CSV`/`WKT`).
-   Verify `GeoPackage` store transactions (`rm_store`) and undo/redo (`WorkspaceCommand`).
-   Verify offscreen `wgpu` rendering (`rm_render`) and cartographic export (`rm_export`).

## Code Review Process

### Self-Review Checklist

Before requesting review:

1.  **Functionality**
    -   Feature works as specified and adheres to `product.md` invariants
    -   Edge cases handled (`WGS 84`, invalid geometries, offline mode)
    -   Error messages in PT-BR are user-friendly and actionable

2.  **Code Quality**
    -   Follows `general.md`, `rustfmt.toml`, and `clippy::pedantic`
    -   UI boundary respected (no `egui`/`eframe` outside `rm_app`)
    -   DRY principle applied; small single-purpose functions

3.  **Testing**
    -   Unit and headless UI tests comprehensive
    -   All workspace tests and budget checks pass

4.  **Security & Licensing**
    -   `unsafe_code = "deny"` maintained
    -   `rustls` uses `ring` provider only (never `aws-lc-rs`)
    -   Third-party licenses tracked in `assets/THIRD_PARTY_LICENSES.txt`

5.  **Performance**
    -   No per-frame allocations in render/label hot paths
    -   Heavy I/O and tessellation offloaded from UI thread

## Commit Guidelines

### Message Format

```
<type>(<scope>): <description>

[optional body]

[optional footer]
```

### Types

-   `feat`: New feature
-   `fix`: Bug fix
-   `docs`: Documentation only
-   `style`: Formatting, missing semicolons, etc.
-   `refactor`: Code change that neither fixes a bug nor adds a feature
-   `test`: Adding missing tests
-   `chore`: Maintenance tasks

### Examples

```bash
git commit -m "feat(render): Add 3D globe camera projection"
git commit -m "fix(io): Handle missing .cpg encoding fallback"
git commit -m "test(core): Add R-tree pruning regression test"
git commit -m "conductor(plan): Mark phase 'F11' as complete"
```

## Definition of Done

A task is complete when:

1.  All code implemented to specification
2.  Unit tests written and passing
3.  Code coverage meets project requirements
4.  Documentation and PT-BR strings complete (if applicable)
5.  Code passes `cargo fmt`, `cargo clippy` (`-D warnings`), `cargo test`, and release budget checks
6.  Implementation notes added to `plan.md`
7.  Changes committed with proper message
8.  Git note with task summary attached to the commit

## Emergency Procedures

### Critical Bug in Production

1.  Create hotfix branch from `main`
2.  Write failing test for bug
3.  Implement minimal fix
4.  Verify `cargo test --workspace` and `verify-release-budget.ps1`
5.  Document in `plan.md`

### Data Loss

1.  Stop all write operations
2.  Restore from latest `%APPDATA%\RustMaps\meus_lugares.gpkg` backup
3.  Verify data integrity
4.  Document incident and update backup procedures

### Security Breach

1.  Review dependencies (`cargo metadata` / advisory check)
2.  Patch vulnerability and regenerate `THIRD_PARTY_LICENSES.txt` if dependencies change
3.  Document and update security procedures

## Continuous Improvement

-   Review workflow periodically
-   Update based on pain points
-   Document lessons learned
-   Keep things simple, fast, and maintainable
