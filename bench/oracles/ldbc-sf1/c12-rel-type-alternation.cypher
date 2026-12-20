// Coverage: relationship-type alternation over two relationship tables
MATCH (:Person {id: 1949})-[:likes_Post|:likes_Comment]->(m)
RETURN count(*) AS likes;
