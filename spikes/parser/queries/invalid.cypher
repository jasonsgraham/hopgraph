//== misspelled clause keyword
//! unknown clause at `RETRUN`; did you mean `RETURN`?
MATCH (n) RETRUN n
//== where without a reading clause
//! a query can't start with WHERE: it follows MATCH, WITH, or CALL … YIELD
WHERE n.age > 3 RETURN n
//== missing closing parenthesis in a node
//! expected `)` to close the node pattern opened at 1:7
MATCH (n:Person RETURN n
//== missing closing bracket in a relationship
//! expected `]` to close the relationship detail opened at 1:11
MATCH (a)-[r:KNOWS->(b) RETURN a
//== arrow split by the bracket
//! expected `-` or `->` after `]`; the arrow is written `->`
MATCH (a)-[r]>(b) RETURN a
//== two arrow heads
//! a relationship has one direction: `<-[…]-` or `-[…]->`
MATCH (a)<-[r]->(b) RETURN a
//== double equals
//! `==` isn't an operator: equality is a single `=`
MATCH (n) WHERE n.age == 3 RETURN n
//== chained comparison
//! comparisons can't be chained: write `1 < n.x AND n.x < 3`
MATCH (n) WHERE 1 < n.x < 3 RETURN n
//== reserved word as variable
//! `match` is reserved: quote it as `` `match` `` to use it as a variable
MATCH (match) RETURN match
//== reserved word as alias
//! `order` is reserved: quote it to use it as an alias
MATCH (n) RETURN n.name AS order
//== empty return
//! expected an expression or `*` after RETURN
MATCH (n) RETURN
//== trailing comma in return
//! expected an expression after `,`
MATCH (n) RETURN n.a, n.b,
//== trailing comma in list
//! expected an expression after `,` in the list
RETURN [1, 2, ]
//== unterminated string
//! unterminated string starting at 1:32
MATCH (n) WHERE n.name = 'Ada RETURN n
//== invalid string escape
//! invalid escape `\q` in string
RETURN 'a\qb'
//== unterminated block comment
//! `/*` has no closing `*/`
MATCH (n) /* comment RETURN n
//== float in a range
//! ranges use two dots and whole numbers: `*1..3`
MATCH (a)-[*1.5]->(b) RETURN b
//== inverted range
//! the lower bound 5 is above the upper bound 2
MATCH (a)-[*5..2]->(b) RETURN b
//== all without shortest
//! expected SHORTEST or WSHORTEST after `* ALL`
MATCH (a)-[* ALL 1..3]->(b) RETURN b
//== inline filter without where
//! expected WHERE after `|` in the inline filter
MATCH (a)-[*1..3 (r, n | r.w > 1)]->(b) RETURN b
//== case without end
//! expected END to close the CASE at 1:18
MATCH (n) RETURN CASE WHEN n.a THEN 1 ELSE 2
//== order without by
//! expected BY after ORDER
MATCH (n) RETURN n ORDER n.name
//== integer too large
//! integer doesn't fit in 64 bits
RETURN 99999999999999999999
//== unexpected character
//! unexpected character `#`
MATCH (n) RETURN n.#name
//== missing pattern after match
//! expected a pattern after MATCH
MATCH RETURN 1
//== missing node after relationship
//! expected a node `(` after the relationship
MATCH (a)-[:KNOWS]-> RETURN a
//== unwind without alias
//! expected AS after the UNWIND expression
UNWIND [1, 2] RETURN 1
//== call without parentheses
//! expected `(` after the procedure name
CALL db.schema YIELD x RETURN x
