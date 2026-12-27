from django.forms.renderers import TemplatesSetting


class Renderer(TemplatesSetting):
    """Forms drawn with the shop's own templates."""

    field_template_name = "forms/field.html"
