# Proposal: eval-code-review

> **Placeholder.**
> This proposal records the intent, stories, scope, and start condition of the change.
> The delta specs, `design.md`, and `tasks.md` are not written yet.
> Each open question below needs an explicit decision before the change is implemented.
> The change does not start until its start condition holds.

## Intent

The localization eval measures how c10r changes an agent's token use and its recovery of the files that a historical fix changed.
Localization exercises `search` and `find` most.
It does not exercise `impact`, `is-tested`, or the references of a changed symbol, which are the answers a reviewer needs when a change can break code outside the diff.

ReviewBench is a public benchmark of AI code review on real pull requests ([review-bench/ReviewBench](https://github.com/review-bench/ReviewBench)).
For each of 219 pull requests it publishes the base and head commits and a reference set of review findings, each labeled as a true or false positive.
A reviewer writes findings for a pull request.
An LLM matcher pairs them with the reference findings, and an LLM classifier labels the findings that match none.
ReviewBench reports grounded precision and recall, computed from the reference labels only, and augmented precision and recall, which add the classifier labels.

This change adds a paired, two-arm code-review eval on ReviewBench pull requests.
It estimates how the c10r treatment changes agent token use, agent turns, and the ReviewBench score against the same agent without c10r.
Before the frozen run it registers benefit, non-inferiority, and harm claims for the ReviewBench score, in the same form as the localization eval.
It reports token use and agent turns as costs and registers a harm claim only for each.

### Evidence that the reference set can show a c10r effect

A reference set built only from findings visible in the diff would not credit findings that need other code.
On 2026-10-29 the reference findings of the 52 Python and Rust pull requests were checked against the `context_required` label that ReviewBench assigns to each finding.
The label comes from the ReviewBench classifier, not from a human.

| `context_required`        | True positives | High severity |
| ------------------------- | -------------- | ------------- |
| `diff-only`               | 232            | 3             |
| `diff-plus-related-files` | 350            | 19            |
| `broader-project-context` | 30             | 3             |

- 380 of 612 true positives (62%) need context outside the diff.
- 22 of 25 high-severity true positives need context outside the diff.
- 50 of 52 pull requests have at least one such true positive.
- About 70 of the 380 messages name a configuration, build, or documentation file, which c10r does not index.
  A sample of the rest names other functions, types, columns, and callers.

The table shows that the reference set contains findings outside the diff.
It does not show that c10r can change the score on them.
Three facts limit that, recorded on 2026-12-01 from the ReviewBench methodology:

- 2,519 of the 2,565 true positives in the full set (98%) come from LLM reviewers that ran without c10r.
  Grounded recall therefore measures how many findings of those reviewers the agent repeats.
  A correct finding that no producer made counts only in the augmented metrics, which depend on the classifier.
- Claude models produced 56% of the true positives (`claude-sonnet-4.6` 46.9%, `claude-opus-4.7` 8.9%).
  ReviewBench states that a reviewer built on a producer's model can gain from overlap with that producer's output.
  If the agent runs a Claude model, the gain applies to both arms, so it raises the baseline score and leaves less room for a c10r effect.
  The judge's `--exclude-producer` option removes a producer's findings from the reference set.
- The baseline agent's recall on the findings that need context outside the diff is not measured.
  If the baseline already finds most of them, c10r has little room to raise the score.

## User Stories

### Story: review-utility-evidence

As a c10r maintainer, I want paired measurements of a coding agent that reviews pull requests with c10r versus the same agent without it, so that statements about how c10r changes review quality, token use, and turns rest on measured estimates and their uncertainty.

> Ladders to north-star outcome 2 (**Blast radius before change**): the eval scores findings about code that a change breaks outside the diff.
> Ladders to the north-star success measure ("an agent trusts c10r enough to stop grepping").

### Story: review-non-harm

As a c10r maintainer, I want a registered test that c10r does not make reviews worse, and a measured token cost, so that I can recommend c10r for review work with its cost stated.

> Ladders to the guiding principle **Calibration over coverage**: a tool that lowers review quality loses the agent's trust.

### Story: c10r-inside-structured-review

As a c10r maintainer, I want to measure the c10r effect when the agent reviews with the `code-review` skill as well as without it, so that I know whether c10r still helps an agent that already searches the codebase in a structured way.

> Ladders to the north-star success measure: an agent that runs a structured review is a heavy searcher, and a heavy searcher is where c10r must replace grep.
> This story is elective (see Elective skill arms).

## Scope

**In scope:**

- Task generation from the ReviewBench corpus manifest at a recorded revision, for the pull requests whose repository languages c10r indexes.
- Two arms that differ only in c10r availability and its instruction prompt, as in the localization eval.
- Scoring of each trial's findings with the ReviewBench judge, using one recorded judge model for both arms.
- Paired estimates with intervals for three axes: total tokens, agent turns, and the ReviewBench score.
- Registered superiority, non-inferiority, harm, and material-harm claims for the ReviewBench score, with boundaries recorded before the frozen run.
- A registered harm claim for total tokens and one for agent turns, and no other claim for either.
- Reuse of the localization eval's runner, telemetry import, and paired token analysis.
- Elective: two more arms in which the agent reviews with the `code-review` skill, one with c10r and one without.

**Out of scope:**

- The Codex harness.
  The skill's own eval proposal compares Claude Code and Codex.

- Registered claims about the skill's own effect.

- Submission to the ReviewBench leaderboard.

- ReviewBench's own Harbor runtime.
  It requires a Docker kernel with nftables egress support and a fixed model endpoint allowlist.

- Changes to c10r behavior, including new language support.
  New language support is a separate change and is this change's start condition.

- Any change to the localization eval's registered claims or frozen results.

## Start condition

The change starts when c10r indexes TypeScript and JavaScript at the semantic tier, which raises the usable pull requests from 52 to 135.
Today c10r indexes Rust and Python, which cover 52 of the 219 pull requests.
The language field is the main language of the repository, so a pull request can also touch files in other languages.

| Language   | Pull requests | Running total with Rust and Python |
| ---------- | ------------- | ---------------------------------- |
| Rust       | 11            | 11                                 |
| Python     | 41            | 52                                 |
| TypeScript | 68            | 120                                |
| JavaScript | 15            | 135                                |
| C#         | 25            | 160                                |
| Go         | 19            | 179                                |

TypeScript and JavaScript together add the most pull requests.
The north star lists Go, C#, and JS/TS beyond v1.
A structural tier for a language (see `retained-utility`) records no references or dependents, so it does not supply the answers this eval measures.

The localization criteria record a standard deviation of 0.794 for the paired log token ratio.
With that value and one trial per pull request, the two-sided 95% interval around a token ratio of 1.00 is:

| Pull requests           | Interval around 1.00 |
| ----------------------- | -------------------- |
| 52                      | 0.81 to 1.24         |
| 135                     | 0.87 to 1.14         |
| 179                     | 0.89 to 1.12         |
| 300 (localization plan) | 0.91 to 1.09         |

The localization token boundary is a ratio of 1.10.
Against that boundary, token non-inferiority is supported only when the estimated ratio is below 0.92 at 52 pull requests, and below 0.98 at 135.
The standard deviation comes from localization trials, so it is a planning value for review trials, not a measurement.
Repeated trials per pull request can narrow the interval.

## Approach

- Each episode gives the agent the repository at the head commit, the base commit, and the pull request title and body.
  The agent writes findings in the ReviewBench findings format.
  The reference findings and the judge stay outside the agent's container.
- The episodes run under Pier with the `claude-code` agent, as the localization trials do.
  The treatment image contains the c10r binary and an index built before the trial.
- The judge runs after the trial with ReviewBench's standalone judging command.
  Its model, version, and settings are part of the recorded criteria.
- The localization trials run with internet access, which Pier needs to install Claude Code.
  The reference findings, the original pull request, its review comments, and its later commits are public.
  The eval needs a rule that keeps them from the agent in both arms, and a checkout that holds no commit later than the head commit.
- Agent turns come from the trial trajectory, as token totals do now.
- The localization eval computes its accuracy interval for one hit-or-miss outcome per instance.
  A ReviewBench score is a ratio per pull request, so the score axis needs its own estimate and interval method.
- A pull request with too few reference true positives gives a recall with a wide interval.
  The analysis needs a rule for those pull requests, decided before the frozen run.

## Elective skill arms

The `code-review` skill (in the `skills` repository) runs a structured review with many subagents.
Its author has a separate eval proposal, dated 2026-10-29, that measures the skill on the 25-PR ReviewBench test set in Claude Code and Codex.

The elective adds the skill as a second factor in Claude Code only:

| Arm            | c10r | `code-review` skill |
| -------------- | ---- | ------------------- |
| baseline       | no   | no                  |
| treatment      | yes  | no                  |
| skill          | no   | yes                 |
| skill-and-c10r | yes  | yes                 |

- The registered claims cover the c10r effect only: treatment against baseline, and skill-and-c10r against skill.
- The report also states the difference between the two c10r effects, and the skill effect, as estimates without registered claims.
  The difference between two paired effects has a wider interval than either effect.
- The skill arms use one pinned commit of the `skills` repository.
  A skill change made after anyone inspects results on a frozen pull request makes that pull request unusable for later skill-arm runs.
- All four arms receive the same headless brief: no user is present, the scope is the base and head commits, and the author's intent is the pull request title and body.
  The c10r arms add the c10r instruction prompt to that brief.

### Cost

The skill's eval proposal records one Claude Code review with the skill at $205 for 3,929 changed lines, which is $0.052 per changed line.
Linear scaling from that one review gives these estimates per skill arm for one pass:

| Pull requests                    | Changed lines | Per skill arm | Both skill arms |
| -------------------------------- | ------------- | ------------- | --------------- |
| 52 (Rust, Python)                | 119,677       | about $6,200  | about $12,400   |
| 135 (add TypeScript, JavaScript) | 371,741       | about $19,300 | about $38,700   |

These are inferences from one recorded review, not measurements.
The non-skill arms cost a small fraction of this.

## Open Questions

- **Primary ReviewBench score.**
  ReviewBench names grounded recall, not augmented recall, as the recall to compare agents by.
  Since 2026-11-23 its leaderboard ranks by grounded F1 on high-severity findings by default.
  The 52 Rust and Python pull requests hold 25 high-severity true positives, which is too few for that score.
  Grounded recall does not penalize extra false positives, and augmented precision does.
  Decide which one is the primary score, or whether both are registered.
- **Score estimate.**
  ReviewBench reports a macro average (the mean of the per-pull-request scores) and a micro average (one ratio over pooled counts).
  Decide which average the paired estimate uses, and its interval method.
  Decide whether the analysis also reports grounded recall on the findings that need context outside the diff.
- **Agent model.**
  The proposal names the `claude-code` agent and no model.
  The localization frozen runs used local models, and the skill cost estimate comes from a hosted model.
  The cost of the non-skill arms has no estimate until the model is chosen.
- **Eligible pull requests.**
  The rule for a pull request whose index build fails, and for one whose changed lines are mostly in a language c10r does not index.
  The rule applies to both arms and is fixed before any trial runs.
- **Network access.**
  Whether the trial containers keep internet access, and what keeps the public reference findings and the original pull request from the agent.
- **Dev and frozen split.**
  The localization eval tunes the prompt on 20 dev instances that the frozen run never sees.
  With 52 pull requests, a dev subset takes a large share of the frozen sample.
  Decide whether to reuse the localization eval's frozen instruction prompt with a short review addition, and so skip most prompt tuning.
- **Repeats.**
  ReviewBench runs each reviewer three times and averages the results.
  Decide whether trials repeat per pull request, and how repeats enter the paired estimates.
- **Judge model.**
  ReviewBench's leaderboard uses Claude Sonnet 5 and its Harbor runtime uses Claude Opus 5.
  A local model costs less and matches less reliably.
  The judge is an LLM, so two judgments of the same findings can differ, and that difference adds to the paired score difference.
  Decide whether the run judges some findings twice to measure it.
- **Boundaries.**
  The accuracy boundary for the ReviewBench score, recorded before the frozen run.
- **Elective arms.**
  Whether the skill arms run, and on which pull requests.
  A subset of the frozen pull requests lowers the cost and the precision of the skill-arm estimates.
- **c10r in subagents.**
  The skill does most of its searching in subagents.
  The c10r binary is on the path of every subagent, but the c10r instruction prompt may reach only the main agent.
  This needs a check before the skill arms run.
- **Turns and tokens with subagents.**
  Decide whether a turn count includes subagent turns, and confirm that the trial telemetry captures subagent tokens.

## Resolved Questions

- 2026-12-01 Token claims: the ReviewBench score is the primary axis and carries the registered claims.
  Token use is reported as a measured cost with a registered harm claim only, because a reviewer that checks code outside the diff is expected to read more.
  Decided with the user.
- 2026-12-01 Start threshold: the change waits for semantic-tier support of TypeScript and JavaScript, which gives 135 pull requests.
  No pilot runs on the 52 Rust and Python pull requests before then.
  Decided with the user.
- 2026-12-01 Turn claims: agent turns are reported as a measured cost with a registered harm claim only, as tokens are.
  Decided with the user.
