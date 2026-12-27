from django.contrib import admin

from .models import Order, OrderItem
from .tasks import send_receipt


class OrderItemInline(admin.TabularInline):
    model = OrderItem
    extra = 0


@admin.register(Order)
class OrderAdmin(admin.ModelAdmin):
    list_display = ["number", "customer", "placed_at", "receipt_sent_at"]
    date_hierarchy = "placed_at"
    inlines = [OrderItemInline]
    actions = ["send_receipts"]

    @admin.action(description="Send the receipts that were not sent")
    def send_receipts(self, request, orders):
        numbers = orders.filter(receipt_sent_at=None).values_list("number", flat=True)
        for number in numbers:
            send_receipt.enqueue(number)
        self.message_user(request, f"Receipts on their way: {len(numbers)}.")

    def has_add_permission(self, request):
        return False

    def has_change_permission(self, request, obj=None):
        return False

    def has_delete_permission(self, request, obj=None):
        return False
