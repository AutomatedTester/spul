from django.db import migrations

CARDS = [("Visa", "4242", 12, 2030), ("Mastercard", "4444", 8, 2028), ("Visa", "0005", 11, 2025)]


def add_sam(apps, schema_editor):
    Customer = apps.get_model("customers", "Customer")
    Card = apps.get_model("customers", "Card")
    sam, _ = Customer.objects.get_or_create(email="sam@example.com", defaults={"name": "Sam Taylor"})
    for brand, last4, month, year in CARDS:
        Card.objects.get_or_create(
            customer=sam, last4=last4, defaults={"brand": brand, "expires_month": month, "expires_year": year}
        )


class Migration(migrations.Migration):
    dependencies = [("customers", "0001_initial")]
    operations = [migrations.RunPython(add_sam, migrations.RunPython.noop)]
