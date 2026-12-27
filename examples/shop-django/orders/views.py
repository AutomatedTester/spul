from django.contrib import messages
from django.shortcuts import get_object_or_404, redirect, render
from django.views.decorators.http import require_http_methods, require_safe

from basket.session import current_basket, latest_basket

from .checkout import CardExpired, NothingToBuy, TotalChanged, place_order
from .forms import CheckoutForm


def confirmed(request, order):
    messages.success(request, "Thank you. Your order is confirmed.")
    return redirect(order)


@require_http_methods(["GET", "HEAD", "POST"])
def checkout(request):
    basket = latest_basket(request) if request.method == "POST" else current_basket(request)
    if not basket or not basket.count():
        return redirect("basket:basket")
    # Pay may be pressed twice: the second time the basket has its order.
    if hasattr(basket, "order"):
        return confirmed(request, basket.order)
    form = CheckoutForm(request.POST if request.method == "POST" else None, customer=request.customer)
    if form.is_valid():
        delivery = form.cleaned_data
        card, total = delivery.pop("card"), delivery.pop("total")
        try:
            order = place_order(basket, request.customer, card, delivery, total)
        except CardExpired:
            form.add_error(None, f"Your {card} expired in {card.expiry}. Choose another card.")
        except TotalChanged:
            form.add_error(None, "Your basket has changed. Check it, and pay the new total.")
        except NothingToBuy:
            return redirect("basket:basket")
        else:
            return confirmed(request, order)
    lines = list(basket.lines())
    context = {"form": form, "lines": lines, "quote": basket.quote(lines)}
    return render(request, "orders/checkout.html", context)


@require_safe
def orders(request):
    return render(request, "orders/orders.html", {"orders": request.customer.orders.all()})


@require_safe
def order(request, number):
    order = get_object_or_404(request.customer.orders, pk=number)
    return render(request, "orders/order.html", {"order": order, "items": order.items.all()})
