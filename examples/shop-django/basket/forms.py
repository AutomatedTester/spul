from django import forms

from catalogue.templatetags.money import pounds

from .models import Discount


class CodeForm(forms.Form):
    code = forms.CharField(
        label="Discount code",
        max_length=30,
        error_messages={"required": "Enter a discount code."},
        widget=forms.TextInput(attrs={"autocomplete": "off", "autocapitalize": "characters", "spellcheck": "false"}),
    )

    def __init__(self, *args, subtotal, **kwargs):
        super().__init__(*args, **kwargs)
        self.subtotal = subtotal

    def clean_code(self):
        code = self.cleaned_data["code"].upper()
        if problem := problem_with(code, self.subtotal):
            raise forms.ValidationError(problem)
        return code


def problem_with(code, subtotal):
    """Why a code takes nothing off a subtotal, if it does not."""
    first = Discount.objects.for_code(code).first()
    if not first:
        return f"{code} is not a discount code."
    if first.minimum > subtotal:
        return f"{first.code} needs a subtotal of {pounds(first.minimum)} or more."
