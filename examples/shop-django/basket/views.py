from contextlib import suppress

from django.shortcuts import redirect, render
from django.views.decorators.http import require_http_methods, require_POST

from .forms import CodeForm, problem_with
from .models import MOST_OF_ONE, BasketPaid, TooMany
from .session import current_basket


def show(request, basket, form=None):
    """The page, or only what changes on it when htmx asked."""
    lines = list(basket.lines()) if basket else []
    context = {"lines": lines, "most": MOST_OF_ONE}
    if lines:
        quote = basket.quote(lines)
        context |= {
            "basket": basket,
            "quote": quote,
            "problem": problem_with(basket.code, quote.subtotal) if basket.code else None,
            "form": form or CodeForm(subtotal=quote.subtotal),
        }
    return render(request, "basket/basket.html" + ("#contents" if request.htmx else ""), context)


def changed(request, basket):
    return show(request, basket) if request.htmx else redirect("basket:basket")


@require_http_methods(["GET", "HEAD", "POST"])
def basket(request):
    """The basket. What is posted to it is a discount code."""
    basket = current_basket(request)
    if request.method != "POST" or not basket:
        return show(request, basket)
    form = CodeForm(request.POST, subtotal=basket.quote().subtotal)
    if not form.is_valid():
        return show(request, basket, form)
    with suppress(BasketPaid):
        basket.use_code(form.cleaned_data["code"])
    return changed(request, basket)


@require_POST
def change_line(request, pk):
    basket = current_basket(request)
    change = request.POST.get("change")
    # A line another tab has removed is as this one wants it, or not worth a word.
    line = basket and basket.lines().filter(pk=pk).first()
    if line:
        # The page offers no more than there may be, and nothing once it is paid for.
        with suppress(TooMany, BasketPaid):
            if change == "remove":
                basket.remove(line.product)
            else:
                basket.add(line.product, 1 if change == "more" else -1)
    return changed(request, basket)


@require_POST
def remove_code(request):
    basket = current_basket(request)
    if basket:
        with suppress(BasketPaid):
            basket.use_code("")
    return changed(request, basket)
