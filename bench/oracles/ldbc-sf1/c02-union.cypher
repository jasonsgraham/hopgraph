// Coverage: UNION (distinct) of two pattern results; no defined order, compared as a multiset
// unordered
MATCH (:Person {id: 1949})-[:hasInterest]->(t:Tag) RETURN t.name AS tag
UNION
MATCH (:Person {id: 1949})<-[:Post_hasCreator]-(:Post)-[:Post_hasTag]->(t:Tag) RETURN t.name AS tag;
