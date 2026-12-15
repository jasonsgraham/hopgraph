COPY `Person` (`id`,`name`) FROM "Person.parquet" (parallel=true);
COPY `City` (`id`,`name`) FROM "City.parquet" (parallel=true);
COPY `knows` (`since`) FROM "knows_Person_Person.parquet" (to='Person', from='Person', parallel=true);
COPY `livesIn` FROM "livesIn_Person_City.parquet" (to='City', from='Person', parallel=true);
COPY `likes` FROM "likes_Person_Person.parquet" (to='Person', from='Person', parallel=true);
COPY `likes` FROM "likes_Person_City.parquet" (to='City', from='Person', parallel=true);
