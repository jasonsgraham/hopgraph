// Coverage: UNION ALL keeps duplicates; compared as a multiset
// unordered
MATCH (:Person {id: 1949})-[:knows]-(f:Person) RETURN f.gender AS gender
UNION ALL
MATCH (:Person {id: 1949})-[:knows]-(:Person)-[:knows]-(f:Person) WHERE f.firstName = 'John' RETURN f.gender AS gender;
