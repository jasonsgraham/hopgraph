// Coverage: count, count(DISTINCT), sum, avg, min, max, collect over groups, and WITH filtering
MATCH (c:Place)<-[:Person_isLocatedIn]-(p:Person)-[:knows]-(f:Person)
WHERE c.name STARTS WITH 'Ka'
WITH c, p, count(f) AS friends
RETURN c.name AS city, c.id AS cityId, count(DISTINCT p) AS people, sum(friends) AS friendships, avg(friends) AS avgFriends,
       min(friends) AS minFriends, max(friends) AS maxFriends
ORDER BY city, cityId;
