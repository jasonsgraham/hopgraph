// Coverage: temporal functions on epoch-millisecond dates: posts per year and month in India
MATCH (p:Post)-[:Post_isLocatedIn]->(:Place {name: 'India'})
WITH to_timestamp(p.creationDate / 1000) AS ts
RETURN date_part('year', ts) AS year, date_part('month', ts) AS month, count(*) AS posts
ORDER BY year, month;
