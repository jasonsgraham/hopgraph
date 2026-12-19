-- Synthetic node-property table for the Parquet filter + aggregate target (M0-30;
-- bench/datasets/README.md). Every value is a function of the row id through DuckDB's hash(), so
-- the table is fully deterministic; the fetch step writes it with one thread, which makes the file
-- byte-for-byte reproducible under the pinned DuckDB version.
--
-- $ROWS and $OUTPUT are substituted by `fetch` (step op `duckdb-sql`).
--
-- Column                  Distribution
-- id          BIGINT      0 .. rows-1, ascending (row-group statistics prune id ranges)
-- label       VARCHAR     8 values: Person 40%, Post 25%, Comment 15%, Organization 8%, Place 5%,
--                         Tag 4%, Forum 2%, University 1%
-- country     VARCHAR     200 values "country_000" .. "country_199", skewed: index = floor(200 u^3)
-- community   INTEGER     0 .. 999,999, power-law sizes: floor(1e6 u^4)
-- year        SMALLINT    1970 .. 2025, uniform
-- score       DOUBLE      uniform [0, 1): `score < p` selects a fraction p of the rows
-- rating      DOUBLE      NULL for 30% of rows, else uniform [1, 5)
-- created     TIMESTAMP   uniform over 2000-01-01 .. 2024-12-31, second resolution
-- active      BOOLEAN     true for 70% of rows
COPY (
    WITH u AS (
        SELECT
            i,
            hash(i + (1::BIGINT << 40))::DOUBLE / 18446744073709551616.0 AS u1,
            hash(i + (2::BIGINT << 40))::DOUBLE / 18446744073709551616.0 AS u2,
            hash(i + (3::BIGINT << 40))::DOUBLE / 18446744073709551616.0 AS u3,
            hash(i + (4::BIGINT << 40))::DOUBLE / 18446744073709551616.0 AS u4,
            hash(i + (5::BIGINT << 40))::DOUBLE / 18446744073709551616.0 AS u5,
            hash(i + (6::BIGINT << 40))::DOUBLE / 18446744073709551616.0 AS u6,
            hash(i + (7::BIGINT << 40))::DOUBLE / 18446744073709551616.0 AS u7,
            hash(i + (8::BIGINT << 40))::DOUBLE / 18446744073709551616.0 AS u8,
            hash(i + (9::BIGINT << 40))::DOUBLE / 18446744073709551616.0 AS u9
        FROM range($ROWS) t(i)
    )
    SELECT
        i AS id,
        CASE
            WHEN u1 < 0.40 THEN 'Person'
            WHEN u1 < 0.65 THEN 'Post'
            WHEN u1 < 0.80 THEN 'Comment'
            WHEN u1 < 0.88 THEN 'Organization'
            WHEN u1 < 0.93 THEN 'Place'
            WHEN u1 < 0.97 THEN 'Tag'
            WHEN u1 < 0.99 THEN 'Forum'
            ELSE 'University'
        END AS label,
        'country_' || lpad(floor(200 * u2 * u2 * u2)::INTEGER::VARCHAR, 3, '0') AS country,
        floor(1000000 * u3 * u3 * u3 * u3)::INTEGER AS community,
        (1970 + floor(56 * u4))::SMALLINT AS year,
        u5 AS score,
        CASE WHEN u6 < 0.3 THEN NULL ELSE 1 + 4 * u7 END AS rating,
        TIMESTAMP '2000-01-01' + to_seconds(floor(u8 * 788918400)::BIGINT) AS created,
        u9 < 0.7 AS active
    FROM u
    ORDER BY i
) TO '$OUTPUT' (FORMAT parquet, COMPRESSION snappy, ROW_GROUP_SIZE 122880);
