from django import forms

from basket.models import MOST_OF_ONE

RANGE = f"Enter a quantity from 1 to {MOST_OF_ONE}."


class AddToBasketForm(forms.Form):
    quantity = forms.IntegerField(
        min_value=1,
        max_value=MOST_OF_ONE,
        initial=1,
        error_messages={"required": RANGE, "invalid": RANGE, "min_value": RANGE, "max_value": RANGE},
    )
