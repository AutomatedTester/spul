from django.db import models
from django.urls import reverse
from django.utils import timezone

from basket.models import Basket
from customers.models import Customer


class Order(models.Model):
    """What was bought, as it was then: products and prices change later."""

    # The first is 1001: see the migration that makes the table.
    number = models.BigAutoField(primary_key=True)
    customer = models.ForeignKey(Customer, on_delete=models.PROTECT, related_name="orders")
    basket = models.OneToOneField(Basket, on_delete=models.PROTECT, related_name="order")
    placed_at = models.DateTimeField(default=timezone.now)

    name = models.CharField(max_length=100)
    address = models.CharField(max_length=200)
    town = models.CharField(max_length=100)
    postcode = models.CharField(max_length=8)

    subtotal = models.PositiveIntegerField()
    discount_code = models.CharField(max_length=30, blank=True)
    discount_percent = models.PositiveSmallIntegerField(default=0)
    discount = models.PositiveIntegerField(default=0)
    vat = models.PositiveIntegerField("VAT")
    total = models.PositiveIntegerField()
    paid_with = models.CharField(max_length=40)

    receipt_sent_at = models.DateTimeField(null=True, blank=True)

    class Meta:
        ordering = ["-number"]

    def __str__(self):
        return f"Order {self.number}"

    def get_absolute_url(self):
        return reverse("orders:order", args=[self.number])


class OrderItem(models.Model):
    order = models.ForeignKey(Order, on_delete=models.CASCADE, related_name="items")
    sku = models.CharField("SKU", max_length=30)
    name = models.CharField(max_length=100)
    price = models.PositiveIntegerField()
    quantity = models.PositiveSmallIntegerField()

    class Meta:
        ordering = ["id"]

    def __str__(self):
        return f"{self.quantity} × {self.name}"

    @property
    def total(self):
        return self.quantity * self.price
