from django.urls import path

from . import views

app_name = "orders"
urlpatterns = [
    path("checkout", views.checkout, name="checkout"),
    path("orders", views.orders, name="orders"),
    path("orders/<int:number>", views.order, name="order"),
]
