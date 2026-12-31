// Builds a page of about 400 elements, as a small web app does after it has loaded.
const add = (parent, tag, name, text = '') => {
  const element = document.createElement(tag);
  if (name) element.className = name;
  element.textContent = text;
  parent.append(element);
  return element;
};

requestAnimationFrame(() => {
  const cards = document.getElementById('cards');
  for (let i = 1; i <= 12; i += 1) {
    const card = add(cards, 'section', 'card');
    add(card, 'h2', '', `Number ${i}`);
    add(card, 'p', 'big', String((i * 1234) % 9999));
    add(card, 'div', 'bar').style.width = `${(i * 37) % 90 + 10}%`;
  }
  const orders = document.getElementById('orders');
  for (let i = 0; i < 60; i += 1) {
    const order = add(orders, 'div', 'order');
    add(order, 'span', '', `#${1000 + i}`);
    add(order, 'span', '', `Order of customer ${i}`);
    add(order, 'span', 'sum', `$${((i * 37) % 900) + 10}.00`);
    add(order, 'button', '', 'Details');
  }
});
