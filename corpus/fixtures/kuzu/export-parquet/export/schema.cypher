CREATE NODE TABLE `Person` (`id` INT64,`name` STRING, PRIMARY KEY(`id`));
CREATE NODE TABLE `City` (`id` INT64,`name` STRING, PRIMARY KEY(`id`));
CREATE REL TABLE `knows` (FROM `Person` TO `Person`, `since` INT64,MANY_MANY);
CREATE REL TABLE `livesIn` (FROM `Person` TO `City`, MANY_MANY);
CREATE REL TABLE `likes` (FROM `Person` TO `Person`, FROM `Person` TO `City`, MANY_MANY);
