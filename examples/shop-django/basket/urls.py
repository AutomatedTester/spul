from django.urls import path

from . import views

app_name = "basket"
urlpatterns = [
    path("basket", views.basket, name="basket"),
    path("basket/lines/<int:pk>", views.change_line, name="line"),
    path("basket/code/remove", views.remove_code, name="remove-code"),
]
