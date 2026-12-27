from django.contrib import admin

from .models import Product
from .templatetags.money import pounds


@admin.register(Product)
class ProductAdmin(admin.ModelAdmin):
    list_display = ["name", "sku", "in_pounds"]
    search_fields = ["name", "sku", "description"]
    prepopulated_fields = {"slug": ["name"]}

    @admin.display(description="price", ordering="price")
    def in_pounds(self, product):
        return pounds(product.price)
