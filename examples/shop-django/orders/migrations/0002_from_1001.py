from django.db import migrations


class Migration(migrations.Migration):
    dependencies = [("orders", "0001_initial")]
    operations = [
        migrations.RunSQL(
            [
                "ALTER TABLE orders_order ALTER COLUMN number SET START WITH 1001",
                # On from the last order, where there are some already.
                """
                SELECT setval(pg_get_serial_sequence('orders_order', 'number'), GREATEST(max(number) + 1, 1001), false)
                FROM orders_order
                """,
            ],
            migrations.RunSQL.noop,
        )
    ]
