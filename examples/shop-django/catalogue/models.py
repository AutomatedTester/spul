from django.db import models
from django.urls import reverse


class ProductQuerySet(models.QuerySet):
    def search(self, words):
        """The products with every word somewhere in their name or description."""
        found = self
        for word in words.split():
            found = found.filter(models.Q(name__icontains=word) | models.Q(description__icontains=word))
        return found


class Product(models.Model):
    sku = models.CharField("SKU", max_length=30, unique=True)
    slug = models.SlugField(unique=True)
    name = models.CharField(max_length=100)
    description = models.TextField()
    price = models.PositiveIntegerField(help_text="In pence.")

    objects = ProductQuerySet.as_manager()

    class Meta:
        ordering = ["id"]

    def __str__(self):
        return self.name

    def get_absolute_url(self):
        return reverse("catalogue:product", args=[self.slug])

    @property
    def picture(self):
        """The templates that may draw it: its own, or one for any product."""
        return [f"catalogue/pictures/{self.slug}.svg", "catalogue/pictures/any.svg"]
