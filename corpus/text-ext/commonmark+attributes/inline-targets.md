Emphasis takes a wrapper: *soft*{.a} and **strong**{#s k=v}, and *a**{.left} keeps the leftover star.

Text attaches by token: word{.w} plain, 1.5{.n}, a_b{.u}, punctuation.{.p} and caf&eacute;{.e}.

A space takes it too: before {.gap} after, and so does a break\
{.hard} line.

Spans, links and code take the block ahead of their own: [x]{.d}{.c}, <http://a.example>{.auto}
and `x`{#first #second}.

Raw html <b>x</b>{.raw} and a delimiter run a**{.run} wrap the last piece.

{.dropped} An opening block has nothing to attach to, and a{} stays text.

| cell{.c} | {.only} |
|----------|---------|
| b        | c       |

Token characters are strict: x{.a.b} and y{k=} and z{k='q'} stay text, while w{#id.with:colons k="a}b"} parses.
