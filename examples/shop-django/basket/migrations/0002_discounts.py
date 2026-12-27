from django.db import migrations

DISCOUNTS = [("WELCOME10", 0, 10), ("BULK", 5000, 5), ("BULK", 10000, 10)]


def add_discounts(apps, schema_editor):
    Discount = apps.get_model("basket", "Discount")
    for code, minimum, percent in DISCOUNTS:
        Discount.objects.get_or_create(code=code, minimum=minimum, defaults={"percent": percent})


class Migration(migrations.Migration):
    dependencies = [("basket", "0001_initial")]
    operations = [migrations.RunPython(add_discounts, migrations.RunPython.noop)]
