---
title: Find related code
---

When you or your agent cannot see the whole codebase, it is easy to write a helper that already exists, or to fix a bug in one copy of some code and miss the others.
Over time this adds duplicate code, and the copies drift apart.
c10r can find existing code before you write new code, and can find every copy before you change one.

This page uses Flask as the example; run the same commands in your own project.
You need [an indexed project](../tutorials/first-project.md).

Pick the command that matches what you know:

| You know...                             | Use       |
| --------------------------------------- | --------- |
| what the code should do, not its name   | `search`  |
| one function, and want others like it   | `similar` |
| one function, and want its exact copies | `clones`  |

## Find code by what it does

Describe the code in plain words:

```sh
c10r search 'DESCRIPTION'
```

For example, before adding a way to load settings from a file to a Flask app, check whether Flask already has one:

```sh
c10r search 'load configuration from a file'
```

```text
...
25 results
  flask::flask::flask::config::Config::from_file  from_file  [method] at src/flask/config.py:256:9
...
```

`Config.from_file` already does this, so you can use it instead of writing your own.
Results are ranked guesses, so read the top few with `c10r get SYMBOL --detail body` before you decide.

## Find code like a function you have

```sh
c10r similar SYMBOL
```

Use this before you add a helper, to see if a similar one exists, or when reviewing a new function, to see if it repeats existing code.
For example:

```sh
c10r similar flask.helpers.url_for
```

```text
...
25 results
  flask::flask::flask::app::Flask::url_for  url_for  [method] at src/flask/app.py:1003:9  [used_by_subject]
...
```

A label after a result tells you how it relates to your function:

| Label             | Meaning                                                   |
| ----------------- | --------------------------------------------------------- |
| `used_by_subject` | Your function calls or refers to this result.             |
| `uses_subject`    | This result calls or refers to your function.             |
| `tests_subject`   | This result is test code that calls your function.        |
| `type_family`     | This result belongs to a parent, child, or sibling class. |

Here, `[used_by_subject]` means `flask.helpers.url_for` calls `Flask.url_for`.
The two look alike because one passes its work to the other.
A labeled result is usually connected code, so it is rarely a duplicate to remove.

To hide every result that has a given label, add `--exclude LABEL`.
For example, `c10r similar flask.helpers.url_for --exclude tests_subject` hides the tests that call `url_for`.
See [similar](../../docs/commands/similar.md) for the exact label rules.

## Find every copy before you change code

If you have duplicated code, you must fix a bug in every copy.
`clones` finds the copies of a function:

```sh
c10r clones SYMBOL
```

For example, before changing `Flask.send_static_file`:

```sh
c10r clones flask.app.Flask.send_static_file
```

```text
...
1 result
  flask::flask::flask::blueprints::Blueprint::send_static_file  send_static_file  [method] at src/flask/blueprints.py:82:9  [exact clone: identical token sequence]  [whole symbol]
```

`Blueprint.send_static_file` is an exact copy, so a fix to one belongs in the other.

`clones` reports two kinds of copy:

- An **exact clone** is the same code, apart from formatting, comments, and decorators.
  You can often replace the copies with one shared function.
- A **variant clone** has the same shape but different names or values, such as a function copied and then renamed, or one with different constants.
  You can often replace the copies with one function that takes the difference as a parameter.

To list all copies in the project, largest first, run `c10r clones` with no symbol.
In Flask, it finds six `Blueprint` methods, such as `before_app_request` and `after_app_request`, that are variant clones of one another.
See [clones](../../docs/commands/clones.md) for how copies are compared.
