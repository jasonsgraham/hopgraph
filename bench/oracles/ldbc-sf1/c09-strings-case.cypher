// Coverage: string functions, STARTS WITH / CONTAINS / ENDS WITH, CASE, and SKIP / LIMIT
MATCH (t:Tag)
WHERE t.name STARTS WITH 'A' AND (t.name CONTAINS '_of_' OR t.name ENDS WITH 's')
RETURN t.name AS name, lower(t.name) AS lowerName, size(t.name) AS length, substring(t.name, 1, 3) AS prefix,
       CASE WHEN size(t.name) > 20 THEN 'long' WHEN size(t.name) > 10 THEN 'medium' ELSE 'short' END AS kind
ORDER BY name
SKIP 5 LIMIT 15;
