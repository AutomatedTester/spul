from django.db import models
from django.utils import timezone


class Customer(models.Model):
    name = models.CharField(max_length=100)
    email = models.EmailField(unique=True)

    def __str__(self):
        return self.name


class Card(models.Model):
    """A card the customer saved. The payment provider has its number."""

    customer = models.ForeignKey(Customer, on_delete=models.CASCADE, related_name="cards")
    brand = models.CharField(max_length=20)
    last4 = models.CharField(max_length=4)
    expires_month = models.PositiveSmallIntegerField()
    expires_year = models.PositiveSmallIntegerField()

    class Meta:
        ordering = ["id"]
        constraints = [
            models.CheckConstraint(condition=models.Q(expires_month__range=(1, 12)), name="card_expires_in_a_month"),
        ]

    def __str__(self):
        return f"{self.brand} ending {self.last4}"

    @property
    def expiry(self):
        return f"{self.expires_month:02}/{self.expires_year}"

    @property
    def expired(self):
        """A card works until the end of its month."""
        today = timezone.now()
        return (self.expires_year, self.expires_month) < (today.year, today.month)

    @property
    def label(self):
        return f"{self}, {'expired' if self.expired else 'expires'} {self.expiry}"
