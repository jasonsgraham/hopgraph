// Coverage: UNWIND, list functions, and the quantifiers all / any / none / single
UNWIND [1949, 1125, 2135, 465] AS pid
MATCH (p:Person {id: pid})-[:knows]-(f:Person)
WITH p, collect(f.birthday) AS birthdays
RETURN p.id AS personId, size(birthdays) AS friends,
       all(b IN birthdays WHERE b > 0) AS allPositive,
       any(b IN birthdays WHERE b < 410227200000) AS anyBornBefore1983,
       none(b IN birthdays WHERE b IS NULL) AS noneMissing,
       single(b IN birthdays WHERE b > 662688000000) AS exactlyOneBornAfter1990
ORDER BY personId;
