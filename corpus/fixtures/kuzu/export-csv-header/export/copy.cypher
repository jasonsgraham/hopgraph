COPY `Person` (`id`,`name`) FROM "Person.csv" (header=true, parallel=true);
COPY `City` (`id`,`name`) FROM "City.csv" (header=true, parallel=true);
COPY `knows` (`since`) FROM "knows_Person_Person.csv" (to='Person', from='Person', header=true, parallel=true);
COPY `livesIn` FROM "livesIn_Person_City.csv" (to='City', from='Person', header=true, parallel=true);
COPY `likes` FROM "likes_Person_Person.csv" (to='Person', from='Person', header=true, parallel=true);
COPY `likes` FROM "likes_Person_City.csv" (to='City', from='Person', header=true, parallel=true);
