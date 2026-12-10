# Dekzer engineering

- Use American English. Keep domain names, types, documentation, interface wording, and runtime behavior in agreement. Use Track for the logical playable entity and reserve recording for the music or audio. The [glossary](docs/glossary.md) defines the domain vocabulary; consult the section for the area you change.
- Dekzer is unreleased. Remove superseded APIs, configuration, behavior, tests and documentation. Migrate valuable settings or retained products deliberately when needed.
- Give each concern one authoritative domain definition, state owner, and policy. Remove superseded implementations and trace every affected consumer and test.
- Register a track and its backing audio in the library before admitting persistent musical analysis. Files browsing only reads retained evidence. Verify new work and reuse compatible committed products.
- Preserve stable track identities, independent browser state, and explicit ownership of asynchronous work. Share interface primitives across surfaces with the same interaction.
- Until public distribution and an explicit compatibility commitment, consolidate each durable store's schema changes into its own `0001_initial.sql`. Keep the numbered runner, explicit generation and digest checks, and unchanged refusal of incompatible databases. Use fresh development profiles. At distribution, freeze the accepted baselines and add immutable numbered migrations thereafter. [Persistence](docs/engineering/persistence.md)
- Preserve personal associations during ordinary use. Use isolated profiles for development and qualification. Reset a permanent profile only at authorized integration.
- Qualify Windows changes with isolated profiles, silent audio, and the private native desktop tools. Keep the Waveform Native dependency and Windows presentation patch pinned together.

## Source and interface contracts

- Use snake_case Rust module directories, filenames, functions, bindings, and fields. Use UpperCamelCase for types and variants, SCREAMING_SNAKE_CASE for constants, and kebab-case Cargo package names. Python tools follow snake_case. Keep historical references to external source and serialized identifiers exact.
- Follow the [GPUI Kit design guide](https://github.com/longbridge/gpui-kit/blob/24bbe05a8345e463355792e6d070f2269aec2e7a/website/docs/design-guides.md) and [coding guide](https://github.com/longbridge/gpui-kit/blob/24bbe05a8345e463355792e6d070f2269aec2e7a/website/docs/coding-guides.md). Check signatures and event routing against the locked crate source. Prefer Kit controls and the shared Materials palette, size tokens and disclosures. Keep physical-pixel geometry at native rendering boundaries.
- Design non-modal by default. Prefer inline editing, contextual popovers, menus, notifications, panels, and dedicated views. Require a concrete interaction-design justification for a modal dialog.
- Keep motion responsive, economical, and interruptible. Honor reduced-motion preferences.
- Give stateful controls stable domain and instance identities. Check name, role, selected, expanded and disabled states, keyboard focus and activation. Exercise nested controls with Enter and Space while global shortcuts are bound.
- Keep recurring subscriptions with the entity that needs them. Use weak entity handles in asynchronous UI callbacks. Bound work and payload residency, cancel superseded requests and check the active generation before publishing. Give every cached result an invalidation and release path.
- Audio rendering must avoid blocking, file I/O, heap allocation and unbounded traversal. Decode and prepare evidence on bounded workers. Keep transport position and waveform presentation on the shared clock.
- Review the final diff and commit coherent changes separately. Build production and qualification executables separately. Keep private engine access controlled and report hosted CI failures. Merge and release require explicit authorization.

## Development workflow

Choose a mission type and a focused outcome. For interface work, reference the [design specification](docs/design-foundations.md). For structure, dependencies, concurrency, playback or persistence, follow the [engineering specification](docs/engineering/README.md). The contracts above apply throughout.

| Mission | Evidence for completion |
| --- | --- |
| Development | Implement the requested user-visible change, run the smallest relevant regression checks and exercise the changed interaction in the native app. Use an incremental build. |
| Engineering review | Inspect the diff from its actual base. Reconcile saved results with the revision, build inputs and workload. Probe suspected regressions and qualify corrections where they can fail. |
| Integration qualification | At an integration or release milestone, run the locked suite, formatting, warnings-denied Clippy across all targets and features, source naming, American English checks, a production build and relevant private native journeys. Record revision, measured DPI, workload, memory, image comparisons and gaps. |

Use one agent by default. Optimize for confidence per test. Extend meaningful existing coverage, consolidate redundant scenarios, and keep expensive verification tied to a specific question. Expand validation when risk or a failure warrants it. Preserve failed runs and repeat affected checks. Reuse applicable evidence and warm builds. [Windows development builds](docs/development-builds.md)

When a mission produces a usable executable, include its actual path or link, build configuration and source revision in the completion report.

Preserve accepted product and interaction decisions across missions. Maintain their implementation status in the [design specification](docs/design-foundations.md) and [frontend handoff](docs/design-review-handoff.md).

For work spanning sessions, keep one short handoff with the branch, revision, objective, decisions, completed work, evidence, open failures, deferred items and exact next action. Update it before an expensive run and when a meaningful result changes the next action. Stop at the mission’s acceptance criteria.

## GitHub spending and merge checks

- Keep GitHub spending at zero. Use only free capacity. Do not purchase subscriptions, additional Actions minutes, or other paid resources.
- Waveform Native uses its local `tools/qualify_local.ps1 -Mode Merge` gate as authoritative qualification for the pushed engine revision. Keep hosted GitHub Actions disabled for that repository.
- Dekzer supplements local qualification with trusted hosted Windows CI when free capacity is available. Promote owner-reviewed revisions through the existing same-repository `integrate/` workflow before granting the job read-only access to the private engine. Check every job result before integration. An actual compilation, Clippy, test, or qualification failure blocks the merge.
- If GitHub blocks a job before execution because of billing, record the run link and the billing diagnostic in the PR. Run the equivalent local checks on the exact reviewed revision and record its commit, tree, commands, and results. Revalidate affected checks if the revision changes.
- Report hosted and local results separately. Passing local evidence on the reviewed revision satisfies a billing-blocked check. This standing exception needs no additional billing approval or job rerun. Preserve independent review, merge authorization, and unrelated branch protections.
- Keep Waveform Native private and preserve the existing read-only dependency authentication and trusted integration branch restrictions.
- Reserve tags for releases. After integration, remove completed mission branches. Preserve unique research, qualification evidence and unpublished work in a self-contained bundle outside the checkout. Restore its refs into an empty repository and verify the graph before deleting archival references.
