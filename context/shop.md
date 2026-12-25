# Demo shop database

The bundled development database uses the `shop` schema. It contains `customers`, `products`, `orders`, `order_items`, and `audit_log`, plus a `vip_customers` view. `order_items` links products to orders; orders link to customers. Amounts are stored in cents. Use this note to help explain the demo schema; never assume this sample describes a real business.
