DELETE FROM "background_jobs" AS "a"
USING "background_jobs" AS "b"
WHERE "a"."queue" = "b"."queue"
  AND "a"."job_type" = 'cleanup'
  AND "b"."job_type" = 'cleanup'
  AND "a"."failed_at" IS NULL
  AND "b"."failed_at" IS NULL
  AND "a"."id" > "b"."id";
CREATE UNIQUE INDEX "index_background_jobs_one_live_cleanup_per_queue"
ON "background_jobs" ("queue")
WHERE "job_type" = 'cleanup' AND "failed_at" IS NULL;
