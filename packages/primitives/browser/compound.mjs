import assert from 'node:assert/strict';

export async function exercise(page, name, audit) {
  const role = (role, name) => page.getByRole(role, { name, exact: true });
  const focus = async locator => {
    await locator.waitFor();
    await page.waitForFunction(el => el === document.activeElement, await locator.elementHandle());
  };
  const hidden = locator => locator.waitFor({ state: 'hidden' });
  const values = key => page.locator('form').evaluate((form, key) => new FormData(form).getAll(key), key);
  const press = key => page.keyboard.press(key);
  if (name === 'radio-group' || name === 'toggle-group') {
    const buttons = role('radio');
    await buttons.first().press('ArrowRight');
    assert.equal(await buttons.nth(1).isChecked(), true);
  } else if (name === 'toggle-group-multiple') {
    await role('checkbox').first().press('Space');
    await role('checkbox').last().press('Space');
    assert.equal(await page.locator('input:checked').count(), 2);
  } else if (name === 'accordion' || name === 'accordion-multiple') {
    const first = role('button', 'What is a primitive?');
    await first.press('Enter');
    await page.getByText('A control you style yourself.').waitFor();
    await role('button', 'Can I use my own CSS?').press('Enter');
    await page.getByText('Yes. Target the parts with classes.').waitFor();
    assert.equal(await page.getByText('A control you style yourself.').isVisible(), name === 'accordion-multiple');
  } else if (name === 'menubar') {
    await page.getByText('File', { exact: true }).filter({ visible: true }).press('Enter');
    await focus(role('menuitem', 'New file'));
    await press('ArrowRight');
    await focus(role('menuitem', 'Undo'));
    await press('Escape');
    await hidden(role('menu'));
  } else if (name === 'portal-tooltip' || name === 'portal-hover') {
    const tip = name === 'portal-tooltip';
    await page.getByText(tip ? 'Shortcut' : 'Profile').focus();
    const content = page.getByText(tip ? 'Control K' : 'Designer');
    await content.waitFor();
    await audit();
    await press('Escape');
    await hidden(content);
  } else if (name === 'compound-navigation') {
    await page.getByText('Explore').first().press('Enter');
    await role('link', 'Latest').waitFor();
    await audit();
    await role('link', 'Latest').press('Escape');
    await hidden(role('link'));
  } else if (name === 'composition') {
    assert.equal(await page.locator('button.merged').textContent(), 'Save draft');
    await role('button').click();
    assert.equal(await page.locator('body').getAttribute('data-saved'), 'yes');
  } else if (name === 'presence') {
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    const notice = page.getByText('Notice');
    await notice.evaluate(el => el.animate({ opacity: [1, 0] }, 60000).pause());
    await role('button').click();
    assert.equal(await notice.getAttribute('data-state'), 'closed');
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => resolve())));
    await role('button').click();
    await notice.evaluate(async el => {
      const animations = el.getAnimations();
      for (const animation of animations) animation.finish();
      await Promise.all(animations.map(a => a.finished));
    });
    assert.equal(await notice.getAttribute('data-state'), 'open');
    assert.equal(await page.locator('body').getAttribute('data-exited'), null);
    await role('button').click();
    await hidden(notice);
    assert.equal(await page.locator('body').getAttribute('data-exited'), 'yes');
    await page.emulateMedia({ reducedMotion: 'reduce' });
  } else if (name === 'compound-select' || name === 'locked-select') {
    const trigger = role('combobox', 'Pick');
    assert.equal(await trigger.textContent(), 'Alpha');
    await trigger.press('ArrowDown');
    await focus(role('option', 'Alpha'));
    await audit();
    await press('Escape');
    await focus(trigger);
    await hidden(role('listbox'));
    await trigger.tap();
    await focus(role('option', 'Alpha'));
    await press('ArrowDown');
    await focus(role('option', 'Beta'));
    await press('Enter');
    await focus(trigger);
    if (name === 'locked-select') {
      assert.equal(await page.locator('body').getAttribute('data-requested'), 'b');
      assert.deepEqual(await values('choice'), ['a']);
      assert.equal(await trigger.textContent(), 'Alpha');
    } else {
      assert.deepEqual(await values('choice'), ['b']);
      await trigger.press('a');
      assert.equal(await trigger.textContent(), 'Alpha');
      await trigger.click();
      await role('listbox').waitFor();
      await role('button', 'Outside').click();
      await hidden(role('listbox'));
    }
  } else if (name === 'range-slider') {
    const low = role('slider', 'Low');
    const high = role('slider', 'High');
    const box = await low.boundingBox();
    assert.ok(box.width >= 24 && box.height >= 24 && box.x > (await high.boundingBox()).x);
    await low.press('ArrowLeft');
    assert.deepEqual(await values('range'), ['21', '80']);
    await low.press('End');
    assert.equal(await page.locator('body').getAttribute('data-commit'), '75,80');
    await low.press('Home');
    const track = await page.locator('.krate-slider-track').boundingBox();
    const y = track.y + track.height / 2;
    await page.mouse.move(track.x + track.width - 1, y);
    await page.mouse.down();
    await page.mouse.move(track.x + track.width / 2, y);
    await page.mouse.up();
    assert.deepEqual(await values('range'), ['50', '80']);
    assert.equal(await page.locator('body').getAttribute('data-commit'), '50,80');
  } else if (name === 'vertical-slider') {
    const slider = role('slider');
    await slider.press('ArrowUp');
    assert.equal(await slider.getAttribute('aria-valuenow'), '24');
    await page.locator('.krate-slider-track').tap();
    assert.equal(await slider.getAttribute('aria-valuenow'), '50');
  } else if (name === 'nested-dialog') {
    await role('button', 'Open').click();
    await focus(role('button', 'Confirm'));
    await press('Enter');
    await focus(role('button', 'Return'));
    await audit();
    await press('Tab');
    await focus(role('button', 'Return'));
    await press('Escape');
    await hidden(role('dialog', 'Review'));
    await focus(role('button', 'Confirm'));
    await press('Escape');
    await focus(role('button', 'Open'));
    assert.equal(await page.locator('[data-kinert]').count(), 0);
  } else if (name === 'submenu') {
    await role('button', 'Options').press('Enter');
    const share = role('menuitem', 'Share');
    await focus(share);
    await press('ArrowRight');
    await focus(role('menuitem', 'Email'));
    await press('ArrowDown');
    await focus(role('menuitem', 'Link'));
    await audit();
    await press('Escape');
    await focus(share);
    await press('ArrowDown');
    await focus(role('menuitemcheckbox'));
    await press('Space');
    assert.equal(await role('menuitemcheckbox').getAttribute('aria-checked'), 'false');
    await press('End');
    await focus(role('menuitemradio', 'Beta'));
    await press('Enter');
    assert.equal(await role('menuitemradio', 'Beta').getAttribute('aria-checked'), 'true');
    await press('Escape');
    await hidden(role('menu'));
  } else if (name === 'portal-popover' || name === 'portal-alert') {
    await role('button').first().click();
    const alert = name === 'portal-alert';
    const panel = role(alert ? 'alertdialog' : 'dialog');
    await focus(role('button', alert ? 'Cancel' : 'Close'));
    await audit();
    if (alert) await press('Space');
    else await page.mouse.click(380, 700);
    await hidden(panel);
  } else if (name === 'compound-password') {
    await role('button', 'Reveal').click();
    assert.equal(await page.locator('input').getAttribute('type'), 'text');
    await press('Space');
    assert.equal(await page.locator('input').getAttribute('type'), 'password');
  } else if (name === 'compound-form') {
    await role('button').click();
    await role('alert').waitFor();
    await role('textbox', 'Nickname').fill('Alex');
    await hidden(role('alert'));
  } else if (name === 'manual-tabs') {
    await role('tab').first().press('ArrowRight');
    await focus(role('tab').last());
    assert.equal(await role('tab').first().getAttribute('aria-selected'), 'true');
    await press('Enter');
    assert.equal(await role('tab').last().getAttribute('aria-selected'), 'true');
  } else if (name === 'swipe-toast') {
    const box = await role('status').boundingBox();
    await page.mouse.move(box.x + 5, box.y + 4);
    await page.mouse.down();
    await page.mouse.move(box.x + 110, box.y + 4);
    await page.mouse.up();
    assert.equal(await page.locator('body').getAttribute('data-swiped'), 'yes');
    await hidden(role('status'));
  } else if (name === 'custom-scroll') {
    await page.locator('[data-krate-scroll-viewport]').evaluate(el => el.scrollTop = el.scrollHeight);
    await page.waitForFunction(() => {
      const thumb = document.querySelector('.krate-scroll-area-thumb');
      return Math.abs(thumb.getBoundingClientRect().bottom - thumb.parentElement.getBoundingClientRect().bottom) < 1;
    });
  } else if (name === 'compound-otp') {
    await role('textbox').first().focus();
    await page.keyboard.type('1234');
    assert.deepEqual(await values('code'), ['1234']);
  } else if (name === 'compound-controls') {
    assert.equal(await role('checkbox').evaluate(el => el.indeterminate), true);
    await role('checkbox').press('Space');
    assert.equal(await role('checkbox').evaluate(el => el.indeterminate), false);
    assert.equal(await role('checkbox').getAttribute('aria-checked'), null);
    assert.equal(await role('checkbox').getAttribute('data-state'), 'checked');
    await role('switch').press('Space');
    assert.equal(await role('switch').isChecked(), true);
    assert.equal(await role('progressbar').getAttribute('aria-valuenow'), '40');
    await page.getByText('RM').waitFor();
  }
}
