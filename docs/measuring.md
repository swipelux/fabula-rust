# Measuring it

`fabula eval questions.toml` asks questions whose answers are known, and says how many were found. Use it before you change a model, a
question or a language setting, and after.

```toml
[[search]]
kind = "same words"                      # only sorts the result
words = "scratched mirror"
finds = ["2026-02-10-harbour.md"]        # the end of the item's id at its source; any one is right

[[search]]
kind = "hidden"
as = "ben"
words = "fifteen percent"
never = ["2026-03-06-harbour-capital.md"]   # may not be found by ben. If it is, this ends with an error

[[reading]]
item = "2026-02-02-northwind.md"
question = "budget"
says = ["80", "eighty"]                  # one answer holds one of these

[[reading]]
item = "2026-03-05-team.md"
question = "wants"
none = true                              # nothing was said, so an answer is a mistake
```

`first` counts the questions whose right text came first, `in 10` those where it was among the first ten. `height` is 1 for a first place, a
half for a second and so on, on average.

[`examples/eval`](../examples/eval) is a made-up company with such questions:

```sh
cd examples/eval && fabula collect && fabula eval questions.toml --as ann
```

Write twenty questions of your own from what people really asked. They tell more than ours.

## What we measured

On `examples/eval`, 24 December 2026, with one model (gpt-6.3-astra) for reading and for `ask`. The set is small, made up, and its
answers were written by us, so take it as a floor and not as a promise.

| | Result |
|---|---|
| Search, the question uses words of the text | 18 of 18, each in first place |
| Search, the question says it differently ("vacation" for "leave") | 5 of 10 |
| The same 10 through `ask`, where a model tries other words | 9 of 10 |
| Reading: answers that were there | 24 of 24 |
| Reading: silent when nothing was said | 8 of 8 |

So word search alone does not bridge different words, and a model that searches mostly does. That is why search by meaning is not built
yet: it would have to beat the third line, not the second.
