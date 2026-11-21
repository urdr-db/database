- `docs`: decision `entry-size-limit`: one B+tree entry stays limited to
  about 1 KB, and every index cuts its entries to fit, instead of storage
  taking larger entries on overflow pages.
