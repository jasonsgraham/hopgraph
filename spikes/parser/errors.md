### misspelled clause keyword

```cypher
MATCH (n) RETRUN n
```

Wanted: unknown clause at `RETRUN`; did you mean `RETURN`?

**rd**

```text
error: expected a clause (MATCH, OPTIONAL MATCH, UNWIND, CALL, WITH, RETURN), found name `RETRUN`
 --> 1:11
  | MATCH (n) RETRUN n
  |           ^^^^^^
  = help: did you mean `RETURN`?
```

**lalrpop**

```text
error: unexpected `RETRUN`; expected one of ",", "-", ";", "<-", "CALL", "MATCH", "OPTIONAL", "RETURN", "UNION", "UNWIND", "WHERE", "WITH"
 --> 1:11
  | MATCH (n) RETRUN n
  |           ^^^^^^
```

**pest**

```text
error: expected EOI, match_clause, rel, WHERE, WITH, RETURN, UNWIND, CALL, UNION
 --> 1:11
  | MATCH (n) RETRUN n
  |           ^
```

### where without a reading clause

```cypher
WHERE n.age > 3 RETURN n
```

Wanted: a query can't start with WHERE: it follows MATCH, WITH, or CALL … YIELD

**rd**

```text
error: expected a clause (MATCH, OPTIONAL MATCH, UNWIND, CALL, WITH, RETURN), found keyword `WHERE`
 --> 1:1
  | WHERE n.age > 3 RETURN n
  | ^^^^^
  = help: WHERE follows MATCH, OPTIONAL MATCH, WITH, or CALL … YIELD
```

**lalrpop**

```text
error: unexpected `WHERE`; expected one of "CALL", "MATCH", "OPTIONAL", "RETURN", "UNWIND", "WITH"
 --> 1:1
  | WHERE n.age > 3 RETURN n
  | ^^^^^
```

**pest**

```text
error: expected single
 --> 1:1
  | WHERE n.age > 3 RETURN n
  | ^
```

### missing closing parenthesis in a node

```cypher
MATCH (n:Person RETURN n
```

Wanted: expected `)` to close the node pattern opened at 1:7

**rd**

```text
error: expected `)`, found keyword `RETURN`
 --> 1:17
  | MATCH (n:Person RETURN n
  |                 ^^^^^^
  = help: to close the `(` at 1:7
```

**lalrpop**

```text
error: unexpected `RETURN`; expected one of "parameter", ")", ":", "{"
 --> 1:17
  | MATCH (n:Person RETURN n
  |                 ^^^^^^
```

**pest**

```text
error: expected label, props
 --> 1:17
  | MATCH (n:Person RETURN n
  |                 ^
```

### missing closing bracket in a relationship

```cypher
MATCH (a)-[r:KNOWS->(b) RETURN a
```

Wanted: expected `]` to close the relationship detail opened at 1:11

**rd**

```text
error: expected `]`, found `->`
 --> 1:19
  | MATCH (a)-[r:KNOWS->(b) RETURN a
  |                   ^^
  = help: to close the `[` at 1:11
```

**lalrpop**

```text
error: unexpected `->`; expected one of "parameter", "*", "]", "{", "|"
 --> 1:19
  | MATCH (a)-[r:KNOWS->(b) RETURN a
  |                   ^^
```

**pest**

```text
error: expected props, var_len
 --> 1:19
  | MATCH (a)-[r:KNOWS->(b) RETURN a
  |                   ^
```

### arrow split by the bracket

```cypher
MATCH (a)-[r]>(b) RETURN a
```

Wanted: expected `-` or `->` after `]`; the arrow is written `->`

**rd**

```text
error: expected `-` or `->` to end the relationship pattern, found `>`
 --> 1:14
  | MATCH (a)-[r]>(b) RETURN a
  |              ^
  = help: write the arrow as `->`, with no space or `]` between `-` and `>`
```

**lalrpop**

```text
error: unexpected `>`; expected one of "-", "->"
 --> 1:14
  | MATCH (a)-[r]>(b) RETURN a
  |              ^
```

**pest**

```text
error: expected props, rel_types, var_len
 --> 1:13
  | MATCH (a)-[r]>(b) RETURN a
  |             ^
```

### two arrow heads

```cypher
MATCH (a)<-[r]->(b) RETURN a
```

Wanted: a relationship has one direction: `<-[…]-` or `-[…]->`

**rd**

```text
error: expected `-`, found `->`
 --> 1:15
  | MATCH (a)<-[r]->(b) RETURN a
  |               ^^
  = help: a relationship pattern has one direction: `<-[…]-` or `-[…]->`
```

**lalrpop**

```text
error: unexpected `->`; expected one of "-"
 --> 1:15
  | MATCH (a)<-[r]->(b) RETURN a
  |               ^^
```

**pest**

```text
error: expected node
 --> 1:16
  | MATCH (a)<-[r]->(b) RETURN a
  |                ^
```

### double equals

```cypher
MATCH (n) WHERE n.age == 3 RETURN n
```

Wanted: `==` isn't an operator: equality is a single `=`

**rd**

```text
error: expected an expression, found `=`
 --> 1:24
  | MATCH (n) WHERE n.age == 3 RETURN n
  |                        ^
  = help: `==` isn't an operator: equality is a single `=`
```

**lalrpop**

```text
error: unexpected `=`; expected one of "double-quoted string", "single-quoted string", "integer", "float", "identifier", "parameter", "quoted name", "(", "+", "-", "[", "{", "CASE", "FALSE", "NULL", "TRUE"
 --> 1:24
  | MATCH (n) WHERE n.age == 3 RETURN n
  |                        ^
```

**pest**

```text
error: expected unary
 --> 1:24
  | MATCH (n) WHERE n.age == 3 RETURN n
  |                        ^
```

### chained comparison

```cypher
MATCH (n) WHERE 1 < n.x < 3 RETURN n
```

Wanted: comparisons can't be chained: write `1 < n.x AND n.x < 3`

**rd**

```text
error: comparisons can't be chained
 --> 1:25
  | MATCH (n) WHERE 1 < n.x < 3 RETURN n
  |                         ^
  = help: write `a < b AND b < c` instead of `a < b < c`
```

**lalrpop**

```text
error: unexpected `<`; expected one of ";", "AND", "CALL", "CONTAINS", "ENDS", "IN", "IS", "MATCH", "OPTIONAL", "OR", "RETURN", "STARTS", "UNION", "UNWIND", "WITH", "XOR"
 --> 1:25
  | MATCH (n) WHERE 1 < n.x < 3 RETURN n
  |                         ^
```

**pest**

```text
error: expected EOI, match_clause, add_op, mul_op, pow_op, prop, slice, index, WITH, RETURN, UNWIND, CALL, UNION, AND, OR, XOR, IN, STARTS, ENDS, CONTAINS, IS
 --> 1:25
  | MATCH (n) WHERE 1 < n.x < 3 RETURN n
  |                         ^
```

### reserved word as variable

```cypher
MATCH (match) RETURN match
```

Wanted: `match` is reserved: quote it as `` `match` `` to use it as a variable

**rd**

```text
error: expected a node variable, found keyword `MATCH`
 --> 1:8
  | MATCH (match) RETURN match
  |        ^^^^^
  = help: `match` is a reserved word; quote it with backticks to use it as a name: `` `match` ``
```

**lalrpop**

```text
error: unexpected `match`; expected one of "identifier", "parameter", "quoted name", ")", ":", "{"
 --> 1:8
  | MATCH (match) RETURN match
  |        ^^^^^
```

**pest**

```text
error: expected label, props, variable
 --> 1:8
  | MATCH (match) RETURN match
  |        ^
```

### reserved word as alias

```cypher
MATCH (n) RETURN n.name AS order
```

Wanted: `order` is reserved: quote it to use it as an alias

**rd**

```text
error: expected a variable after AS, found keyword `ORDER`
 --> 1:28
  | MATCH (n) RETURN n.name AS order
  |                            ^^^^^
  = help: `order` is a reserved word; quote it with backticks to use it as a name: `` `order` ``
```

**lalrpop**

```text
error: unexpected `order`; expected one of "identifier", "quoted name"
 --> 1:28
  | MATCH (n) RETURN n.name AS order
  |                            ^^^^^
```

**pest**

```text
error: expected variable
 --> 1:28
  | MATCH (n) RETURN n.name AS order
  |                            ^
```

### empty return

```cypher
MATCH (n) RETURN
```

Wanted: expected an expression or `*` after RETURN

**rd**

```text
error: expected an expression or `*` after RETURN, found end of input
 --> 1:17
  | MATCH (n) RETURN
  |                 ^
```

**lalrpop**

```text
error: unexpected end of input; expected one of "double-quoted string", "single-quoted string", "integer", "float", "identifier", "parameter", "quoted name", "(", "*", "+", "-", "[", "{", "CASE", "DISTINCT", "FALSE", "NOT", "NULL", "TRUE"
 --> 1:17
  | MATCH (n) RETURN
  |                 ^
```

**pest**

```text
error: expected projection
 --> 1:17
  | MATCH (n) RETURN
  |                 ^
```

### trailing comma in return

```cypher
MATCH (n) RETURN n.a, n.b,
```

Wanted: expected an expression after `,`

**rd**

```text
error: expected an expression, found end of input
 --> 1:27
  | MATCH (n) RETURN n.a, n.b,
  |                           ^
```

**lalrpop**

```text
error: unexpected end of input; expected one of "double-quoted string", "single-quoted string", "integer", "float", "identifier", "parameter", "quoted name", "(", "+", "-", "[", "{", "CASE", "FALSE", "NOT", "NULL", "TRUE"
 --> 1:27
  | MATCH (n) RETURN n.a, n.b,
  |                           ^
```

**pest**

```text
error: expected not_expr
 --> 1:27
  | MATCH (n) RETURN n.a, n.b,
  |                           ^
```

### trailing comma in list

```cypher
RETURN [1, 2, ]
```

Wanted: expected an expression after `,` in the list

**rd**

```text
error: expected an expression after `,`, found `]`
 --> 1:15
  | RETURN [1, 2, ]
  |               ^
  = help: remove the trailing comma
```

**lalrpop**

```text
error: unexpected `]`; expected one of "double-quoted string", "single-quoted string", "integer", "float", "identifier", "parameter", "quoted name", "(", "+", "-", "[", "{", "CASE", "FALSE", "NOT", "NULL", "TRUE"
 --> 1:15
  | RETURN [1, 2, ]
  |               ^
```

**pest**

```text
error: expected not_expr
 --> 1:15
  | RETURN [1, 2, ]
  |               ^
```

### unterminated string

```cypher
MATCH (n) WHERE n.name = 'Ada RETURN n
```

Wanted: unterminated string starting at 1:32

**rd**

```text
error: unterminated string: the opening quote has no closing one
 --> 1:26
  | MATCH (n) WHERE n.name = 'Ada RETURN n
  |                          ^
```

**lalrpop**

```text
error: invalid token
 --> 1:26
  | MATCH (n) WHERE n.name = 'Ada RETURN n
  |                          ^
```

**pest**

```text
error: expected unary
 --> 1:26
  | MATCH (n) WHERE n.name = 'Ada RETURN n
  |                          ^
```

### invalid string escape

```cypher
RETURN 'a\qb'
```

Wanted: invalid escape `\q` in string

**rd**

```text
error: invalid escape `\q` in string
 --> 1:10
  | RETURN 'a\qb'
  |          ^^
  = help: valid escapes are \n \t \r \b \f \\ \' \" and \uXXXX
```

**lalrpop**

```text
error: invalid escape `\q` in string
 --> 1:8
  | RETURN 'a\qb'
  |        ^^^^^^
```

**pest**

```text
error: expected projection
 --> 1:8
  | RETURN 'a\qb'
  |        ^
```

### unterminated block comment

```cypher
MATCH (n) /* comment RETURN n
```

Wanted: `/*` has no closing `*/`

**rd**

```text
error: unterminated comment: `/*` has no closing `*/`
 --> 1:11
  | MATCH (n) /* comment RETURN n
  |           ^^
```

**lalrpop**

```text
error: unexpected `/`; expected one of ",", "-", ";", "<-", "CALL", "MATCH", "OPTIONAL", "RETURN", "UNION", "UNWIND", "WHERE", "WITH"
 --> 1:11
  | MATCH (n) /* comment RETURN n
  |           ^
```

**pest**

```text
error: expected EOI, match_clause, rel, WHERE, WITH, RETURN, UNWIND, CALL, UNION
 --> 1:11
  | MATCH (n) /* comment RETURN n
  |           ^
```

### float in a range

```cypher
MATCH (a)-[*1.5]->(b) RETURN b
```

Wanted: ranges use two dots and whole numbers: `*1..3`

**rd**

```text
error: expected a range such as `1..3`, found number `1.5`
 --> 1:13
  | MATCH (a)-[*1.5]->(b) RETURN b
  |             ^^^
  = help: ranges use two dots and whole numbers: `*1..3`
```

**lalrpop**

```text
error: unexpected `1.5`; expected one of "integer", "parameter", "(", "..", "]", "{", "ACYCLIC", "ALL", "SHORTEST", "TRAIL", "WSHORTEST"
 --> 1:13
  | MATCH (a)-[*1.5]->(b) RETURN b
  |             ^^^
```

**pest**

```text
error: expected props, var_filter
 --> 1:14
  | MATCH (a)-[*1.5]->(b) RETURN b
  |              ^
```

### inverted range

```cypher
MATCH (a)-[*5..2]->(b) RETURN b
```

Wanted: the lower bound 5 is above the upper bound 2

**rd**

```text
error: invalid range: the lower bound 5 is above the upper bound 2
 --> 1:16
  | MATCH (a)-[*5..2]->(b) RETURN b
  |                ^
```

**lalrpop**

```text
error: invalid range: the lower bound 5 is above the upper bound 2
 --> 1:16
  | MATCH (a)-[*5..2]->(b) RETURN b
  |                ^
```

**pest**

```text
error: invalid range: the lower bound 5 is above the upper bound 2
 --> 1:16
  | MATCH (a)-[*5..2]->(b) RETURN b
  |                ^
```

### all without shortest

```cypher
MATCH (a)-[* ALL 1..3]->(b) RETURN b
```

Wanted: expected SHORTEST or WSHORTEST after `* ALL`

**rd**

```text
error: expected `SHORTEST` or `WSHORTEST` after `* ALL`, found number `1`
 --> 1:18
  | MATCH (a)-[* ALL 1..3]->(b) RETURN b
  |                  ^
```

**lalrpop**

```text
error: unexpected `1`; expected one of "SHORTEST", "WSHORTEST"
 --> 1:18
  | MATCH (a)-[* ALL 1..3]->(b) RETURN b
  |                  ^
```

**pest**

```text
error: expected SHORTEST, WSHORTEST
 --> 1:18
  | MATCH (a)-[* ALL 1..3]->(b) RETURN b
  |                  ^
```

### inline filter without where

```cypher
MATCH (a)-[*1..3 (r, n | r.w > 1)]->(b) RETURN b
```

Wanted: expected WHERE after `|` in the inline filter

**rd**

```text
error: expected `WHERE`, found name `r`
 --> 1:26
  | MATCH (a)-[*1..3 (r, n | r.w > 1)]->(b) RETURN b
  |                          ^
```

**lalrpop**

```text
error: unexpected `r`; expected one of "WHERE"
 --> 1:26
  | MATCH (a)-[*1..3 (r, n | r.w > 1)]->(b) RETURN b
  |                          ^
```

**pest**

```text
error: expected WHERE
 --> 1:26
  | MATCH (a)-[*1..3 (r, n | r.w > 1)]->(b) RETURN b
  |                          ^
```

### case without end

```cypher
MATCH (n) RETURN CASE WHEN n.a THEN 1 ELSE 2
```

Wanted: expected END to close the CASE at 1:18

**rd**

```text
error: expected `END`, found end of input
 --> 1:45
  | MATCH (n) RETURN CASE WHEN n.a THEN 1 ELSE 2
  |                                             ^
  = help: to close the CASE at 1:18
```

**lalrpop**

```text
error: unexpected end of input; expected one of "END"
 --> 1:45
  | MATCH (n) RETURN CASE WHEN n.a THEN 1 ELSE 2
  |                                             ^
```

**pest**

```text
error: expected comp_op, add_op, mul_op, pow_op, prop, slice, index, AND, OR, XOR, IN, STARTS, ENDS, CONTAINS, IS, END
 --> 1:45
  | MATCH (n) RETURN CASE WHEN n.a THEN 1 ELSE 2
  |                                             ^
```

### order without by

```cypher
MATCH (n) RETURN n ORDER n.name
```

Wanted: expected BY after ORDER

**rd**

```text
error: expected `BY`, found name `n`
 --> 1:26
  | MATCH (n) RETURN n ORDER n.name
  |                          ^
```

**lalrpop**

```text
error: unexpected `n`; expected one of "BY"
 --> 1:26
  | MATCH (n) RETURN n ORDER n.name
  |                          ^
```

**pest**

```text
error: expected BY
 --> 1:26
  | MATCH (n) RETURN n ORDER n.name
  |                          ^
```

### integer too large

```cypher
RETURN 99999999999999999999
```

Wanted: integer doesn't fit in 64 bits

**rd**

```text
error: integer is too large: it doesn't fit in 64 bits
 --> 1:8
  | RETURN 99999999999999999999
  |        ^^^^^^^^^^^^^^^^^^^^
```

**lalrpop**

```text
error: integer is too large: it doesn't fit in a signed 64-bit integer
 --> 1:8
  | RETURN 99999999999999999999
  |        ^^^^^^^^^^^^^^^^^^^^
```

**pest**

```text
error: integer is too large: it doesn't fit in a signed 64-bit integer
 --> 1:8
  | RETURN 99999999999999999999
  |        ^^^^^^^^^^^^^^^^^^^^
```

### unexpected character

```cypher
MATCH (n) RETURN n.#name
```

Wanted: unexpected character `#`

**rd**

```text
error: unexpected character `#`
 --> 1:20
  | MATCH (n) RETURN n.#name
  |                    ^
```

**lalrpop**

```text
error: invalid token
 --> 1:20
  | MATCH (n) RETURN n.#name
  |                    ^
```

**pest**

```text
error: expected symbol
 --> 1:20
  | MATCH (n) RETURN n.#name
  |                    ^
```

### missing pattern after match

```cypher
MATCH RETURN 1
```

Wanted: expected a pattern after MATCH

**rd**

```text
error: expected `(` to start a node pattern, found keyword `RETURN`
 --> 1:7
  | MATCH RETURN 1
  |       ^^^^^^
```

**lalrpop**

```text
error: unexpected `RETURN`; expected one of "identifier", "quoted name", "("
 --> 1:7
  | MATCH RETURN 1
  |       ^^^^^^
```

**pest**

```text
error: expected pattern
 --> 1:7
  | MATCH RETURN 1
  |       ^
```

### missing node after relationship

```cypher
MATCH (a)-[:KNOWS]-> RETURN a
```

Wanted: expected a node `(` after the relationship

**rd**

```text
error: expected `(` to start a node pattern, found keyword `RETURN`
 --> 1:22
  | MATCH (a)-[:KNOWS]-> RETURN a
  |                      ^^^^^^
```

**lalrpop**

```text
error: unexpected `RETURN`; expected one of "("
 --> 1:22
  | MATCH (a)-[:KNOWS]-> RETURN a
  |                      ^^^^^^
```

**pest**

```text
error: expected node
 --> 1:22
  | MATCH (a)-[:KNOWS]-> RETURN a
  |                      ^
```

### unwind without alias

```cypher
UNWIND [1, 2] RETURN 1
```

Wanted: expected AS after the UNWIND expression

**rd**

```text
error: expected `AS`, found keyword `RETURN`
 --> 1:15
  | UNWIND [1, 2] RETURN 1
  |               ^^^^^^
```

**lalrpop**

```text
error: unexpected `RETURN`; expected one of "AS"
 --> 1:15
  | UNWIND [1, 2] RETURN 1
  |               ^^^^^^
```

**pest**

```text
error: expected comp_op, add_op, mul_op, pow_op, prop, slice, index, AS, AND, OR, XOR, IN, STARTS, ENDS, CONTAINS, IS
 --> 1:15
  | UNWIND [1, 2] RETURN 1
  |               ^
```

### call without parentheses

```cypher
CALL db.schema YIELD x RETURN x
```

Wanted: expected `(` after the procedure name

**rd**

```text
error: expected `(`, found keyword `YIELD`
 --> 1:16
  | CALL db.schema YIELD x RETURN x
  |                ^^^^^
```

**lalrpop**

```text
error: unexpected `YIELD`; expected one of "(", "."
 --> 1:16
  | CALL db.schema YIELD x RETURN x
  |                ^^^^^
```

**pest**

```text
error: expected single
 --> 1:1
  | CALL db.schema YIELD x RETURN x
  | ^
```

