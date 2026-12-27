from django import template

register = template.Library()


@register.filter
def pounds(pence):
    """An amount in pence as it is read: ``£1,234.50``."""
    return f"£{pence // 100:,}.{pence % 100:02}"
