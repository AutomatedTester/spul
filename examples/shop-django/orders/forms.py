from django import forms
from localflavor.gb.forms import GBPostcodeField

from customers.models import Card


class CardField(forms.ModelChoiceField):
    widget = forms.RadioSelect

    def label_from_instance(self, card):
        return card.label


def text(label, wanted, autocomplete, max_length):
    return forms.CharField(
        label=label,
        max_length=max_length,
        error_messages={"required": f"Enter your {wanted}."},
        widget=forms.TextInput(attrs={"autocomplete": autocomplete}),
    )


class CheckoutForm(forms.Form):
    name = text("Full name", "full name", "name", 100)
    address = text("Address", "address", "street-address", 200)
    town = text("Town or city", "town or city", "address-level2", 100)
    postcode = GBPostcodeField(
        label="Postcode",
        error_messages={
            "required": "Enter your postcode.",
            "invalid": "Enter a full UK postcode, such as EH1 1YZ.",
        },
        widget=forms.TextInput(attrs={"autocomplete": "postal-code"}),
    )
    # What the page said Pay would charge.
    total = forms.IntegerField(required=False, widget=forms.HiddenInput)
    card = CardField(
        label="Saved cards",
        queryset=Card.objects.none(),
        empty_label=None,
        error_messages={"required": "Choose a card.", "invalid_choice": "Choose a card."},
    )

    def __init__(self, *args, customer, **kwargs):
        super().__init__(*args, **kwargs)
        self.fields["card"].queryset = customer.cards.all()
