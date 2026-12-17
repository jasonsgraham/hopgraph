//== node scan
MATCH (n) RETURN n
//== label and property
MATCH (p:Person) RETURN p.name
//== multiple labels
MATCH (p:Person:Employee) RETURN p
//== property map
MATCH (p:Person {name: 'Ada', born: 1815}) RETURN p
//== parameter map
MATCH (p:Person $props) RETURN p
//== directed right
MATCH (a)-[:KNOWS]->(b) RETURN a, b
//== directed left
MATCH (a)<-[r:KNOWS]-(b) RETURN r
//== undirected
MATCH (a)-[r]-(b) RETURN r
//== bare arrows
MATCH (a)-->(b)<--(c)--(d) RETURN d
//== type alternation
MATCH (a)-[r:KNOWS|LIKES]->(b) RETURN r
//== type alternation with colons
MATCH (a)-[r:KNOWS|:LIKES|:FOLLOWS]->(b) RETURN r
//== relationship properties
MATCH (a)-[r:KNOWS {since: 2020}]->(b) RETURN r
//== chain of hops
MATCH (a:Person)-[:KNOWS]->(b)-[:LIVES_IN]->(c:City) RETURN c.name
//== several patterns
MATCH (a:Person), (b:City) RETURN a, b
//== path variable
MATCH p = (a)-[:KNOWS]->(b) RETURN p
//== variable length any
MATCH (a)-[:KNOWS*]->(b) RETURN b
//== variable length exact
MATCH (a)-[:KNOWS*2]->(b) RETURN b
//== variable length range
MATCH (a)-[r:KNOWS*1..3]->(b) RETURN r
//== variable length upper only
MATCH (a)-[:KNOWS*..5]->(b) RETURN b
//== variable length lower only
MATCH (a)-[:KNOWS*2..]->(b) RETURN b
//== variable length with properties
MATCH (a)-[:KNOWS*1..2 {weight: 1}]->(b) RETURN b
//== kuzu shortest
MATCH (a:Person)-[e:KNOWS* SHORTEST 1..5]->(b:Person) RETURN e
//== kuzu all shortest
MATCH (a)-[e* ALL SHORTEST 1..3]-(b) RETURN e
//== kuzu weighted shortest
MATCH p = (a)-[e:ROAD* WSHORTEST(length)]->(b) RETURN p
//== kuzu all weighted shortest
MATCH (a)-[e:ROAD* ALL WSHORTEST(length) 1..10]->(b) RETURN e
//== kuzu inline filter
MATCH (a)-[e:KNOWS*1..3 (r, n | WHERE r.since > 2000 AND n.age > 30)]->(b) RETURN b
//== kuzu inline filter with placeholder
MATCH (a)-[e:KNOWS* SHORTEST 1..4 (r, _ | WHERE r.weight < 10)]->(b) RETURN e
//== kuzu trail
MATCH (a)-[e:KNOWS* TRAIL 2..3]->(b) RETURN e
//== kuzu acyclic
MATCH (a)-[e* ACYCLIC 1..3]-(b) RETURN e
//== shortestPath function
MATCH p = shortestPath((a:Person)-[:KNOWS*]-(b:Person)) RETURN p
//== allShortestPaths function
MATCH p = allShortestPaths((a)-[*..6]->(b)) RETURN p
//== where comparison
MATCH (n:Person) WHERE n.age >= 18 RETURN n
//== where boolean precedence
MATCH (n) WHERE n.a = 1 OR n.b = 2 AND NOT n.c = 3 XOR n.d <> 4 RETURN n
//== where string predicates
MATCH (n) WHERE n.name STARTS WITH 'A' AND n.name ENDS WITH 'a' AND n.bio CONTAINS 'math' RETURN n
//== where in list
MATCH (n) WHERE n.id IN [1, 2, 3] RETURN n
//== is null and is not null
MATCH (n) WHERE n.email IS NULL OR n.phone IS NOT NULL RETURN n
//== predicate binds tighter than comparison
MATCH (n) WHERE n.x IN $xs = true RETURN n
//== optional match
MATCH (a:Person) OPTIONAL MATCH (a)-[:OWNS]->(c:Car) RETURN a, c
//== with and aggregate
MATCH (a)-[:KNOWS]->(b) WITH a, count(*) AS friends WHERE friends > 10 RETURN a.name, friends
//== count distinct
MATCH (a)-[:KNOWS]->(b) RETURN count(DISTINCT b) AS n
//== return star
MATCH (n) RETURN *
//== return distinct
MATCH (n:Person) RETURN DISTINCT n.city
//== order skip limit
MATCH (n) RETURN n.name AS name ORDER BY n.age DESC, name ASC SKIP 10 LIMIT 5
//== order ascending descending words
MATCH (n) RETURN n ORDER BY n.a ASCENDING, n.b DESCENDING
//== with order then where
MATCH (n) WITH n ORDER BY n.score DESC LIMIT 3 WHERE n.score > 0 RETURN n
//== unwind
UNWIND [1, 2, 3] AS x RETURN x * 2 AS doubled
//== unwind parameter
UNWIND $rows AS row MATCH (p:Paper {id: row.paper_id}) RETURN row.label, avg(p.year)
//== call procedure
CALL db.schema()
//== call with arguments and yield
CALL hopgraph.algo.pagerank('g', {damping: 0.85, iterations: 20}) YIELD node, score RETURN node, score ORDER BY score DESC LIMIT 10
//== call yield alias and where
CALL hopgraph.algo.wcc('g') YIELD node AS n, component AS c WHERE c = 0 RETURN n
//== arithmetic precedence
RETURN 1 + 2 * 3 - 4 / 2 % 3 AS x
//== power and unary minus
RETURN -2 ^ 2 AS x, -(2 ^ 2) AS y, +3 AS z
//== parenthesized expression
RETURN (1 + 2) * 3 AS x
//== literals
RETURN 42, 3.14, 6.02e23, 1e-3, 'single', "double", true, FALSE, null
//== string escapes
RETURN 'it\'s', "say \"hi\"", 'tab\there', 'line\nbreak', 'snow \u2603', 'back\\slash'
//== list and map literals
RETURN [1, 'two', [3]], {name: 'Ada', tags: ['a', 'b'], nested: {k: 1}}, [], {}
//== index and slice
RETURN $list[0], $list[1..3], $list[..2], $list[2..], $map.key
//== function calls
RETURN toUpper('a'), size([1, 2]), coalesce(null, 1), date.truncate('month', $d)
//== case simple
MATCH (n) RETURN CASE n.kind WHEN 'a' THEN 1 WHEN 'b' THEN 2 ELSE 0 END AS k
//== case searched
MATCH (n) RETURN CASE WHEN n.age < 18 THEN 'minor' ELSE 'adult' END AS group
//== keywords as labels types and keys
MATCH (o:Order)-[r:IN]->(c:Match {limit: 1, end: 2}) RETURN o.count, r.order, c.return
//== quoted names
MATCH (`my node`:`Label With Spaces`)-[`rel`:`TYPE-1`]->(`match`) RETURN `my node`.`a``b`, `match`
//== union
MATCH (a:Person) RETURN a.name AS name UNION MATCH (b:Company) RETURN b.name AS name
//== union all
RETURN 1 AS x UNION ALL RETURN 2 AS x UNION RETURN 3 AS x
//== case-insensitive keywords
match (n:Person) where n.age > 30 return n.name order by n.name limit 1
//== comments and whitespace
// a comment line
MATCH (n) /* a block
comment */ RETURN n // trailing
//== trailing semicolon
MATCH (n) RETURN n;
//== multi-line query
MATCH (a:Person)
  -[:KNOWS*1..2]->
  (b:Person)
WHERE a <> b
RETURN b.name AS name, count(*) AS paths
ORDER BY paths DESC
