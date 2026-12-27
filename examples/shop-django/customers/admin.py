from django.contrib import admin

from .models import Card, Customer


class CardInline(admin.TabularInline):
    model = Card
    extra = 0


@admin.register(Customer)
class CustomerAdmin(admin.ModelAdmin):
    list_display = ["name", "email"]
    inlines = [CardInline]
