from django.db import migrations

PRODUCTS = [
    (
        "BEANS-250",
        "house-blend-beans",
        "House blend beans, 250 g",
        850,
        "Chocolate and hazelnut, roasted in small batches every Tuesday.",
    ),
    ("MUG", "enamel-mug", "Enamel mug", 1200, "Holds 350 ml, survives a campfire, and chips with character."),
    (
        "FILTERS-100",
        "paper-filters",
        "Paper filters, pack of 100",
        450,
        "Unbleached cones for one to four cups.",
    ),
    ("GRINDER", "hand-grinder", "Hand grinder", 3995, "Steel burrs, eighteen settings, and no batteries."),
]


def add_products(apps, schema_editor):
    Product = apps.get_model("catalogue", "Product")
    for sku, slug, name, price, description in PRODUCTS:
        Product.objects.get_or_create(
            sku=sku, defaults={"slug": slug, "name": name, "price": price, "description": description}
        )


class Migration(migrations.Migration):
    dependencies = [("catalogue", "0001_initial")]
    operations = [migrations.RunPython(add_products, migrations.RunPython.noop)]
